use std::time::Duration;

use j2k::{J2kLosslessSamples, ReversibleTransform};
use wsi_rs::Slide;

use crate::encode::{self, EncodedDicomJ2kFrame};
use crate::error::Error;
use crate::options::{CodecValidation, TransferSyntax};
use crate::tile::PixelProfile;

use super::{
    cpu_batch::{
        frame_batch_len, map_cpu_frames, prepare_cpu_input_batch, read_and_prepare_region,
        CpuRegionReadRequest,
    },
    frame_region::{OutputFrameRect, PreparedCpuRegion},
    jpeg_baseline::JpegBaselineFrameLocation,
    lossless_j2k_plan::LosslessJ2kPlannedFrame,
};

const CPU_INPUT_BATCH_PARALLEL_MEMORY_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub(super) struct LosslessJ2kCpuBatchSettings {
    pub(super) transfer_syntax: TransferSyntax,
    pub(super) codec_validation: CodecValidation,
    pub(super) j2k_decomposition_levels: Option<u8>,
    pub(super) reversible_transform: ReversibleTransform,
    pub(super) max_prepared_frame_bytes: u64,
}

pub(super) type LosslessJ2kCpuBatchFrame = OutputFrameRect;

pub(super) struct LosslessJ2kCpuBatchOutcome {
    pub(super) encoded: Result<EncodedDicomJ2kFrame, Error>,
    pub(super) profile: PixelProfile,
    pub(super) input_decode_duration: Duration,
    pub(super) compose_duration: Duration,
}

pub(super) fn encode_cpu_input_lossless_j2k_tile_batch(
    slide: &Slide,
    level: &wsi_rs::Level,
    settings: LosslessJ2kCpuBatchSettings,
    location: JpegBaselineFrameLocation,
    frames: &[LosslessJ2kCpuBatchFrame],
    tile_size: u32,
) -> Result<Vec<LosslessJ2kCpuBatchOutcome>, Error> {
    let mut outcomes = Vec::new();
    for batch in frames.chunks(frame_batch_len(tile_size, tile_size)) {
        let prepared = prepare_cpu_input_batch(
            slide,
            level,
            location,
            batch,
            tile_size,
            tile_size,
            settings.max_prepared_frame_bytes,
        )?;
        outcomes.extend(encode_prepared_lossless_j2k_cpu_batch(
            settings, &prepared, tile_size,
        )?);
    }
    Ok(outcomes)
}

pub(super) fn encode_cpu_input_lossless_j2k_planned_batch(
    slide: &Slide,
    level: &wsi_rs::Level,
    settings: LosslessJ2kCpuBatchSettings,
    location: JpegBaselineFrameLocation,
    planned: &[LosslessJ2kPlannedFrame],
    indices: &[usize],
    tile_size: u32,
) -> Result<Vec<(usize, LosslessJ2kCpuBatchOutcome)>, Error> {
    let frames = indices
        .iter()
        .map(|&idx| {
            let planned = &planned[idx];
            planned.rect()
        })
        .collect::<Vec<_>>();
    let outcomes = encode_cpu_input_lossless_j2k_tile_batch(
        slide, level, settings, location, &frames, tile_size,
    )?;
    Ok(indices.iter().copied().zip(outcomes).collect())
}

pub(super) fn encode_prepared_lossless_j2k_cpu_batch(
    settings: LosslessJ2kCpuBatchSettings,
    prepared: &[PreparedCpuRegion],
    tile_size: u32,
) -> Result<Vec<LosslessJ2kCpuBatchOutcome>, Error> {
    let max_bytes_per_pixel = prepared
        .iter()
        .map(|tile| u64::from(tile.profile.components) * u64::from(tile.profile.bits_allocated / 8))
        .max()
        .unwrap_or(1);
    let workers = cpu_input_batch_worker_count(
        prepared.len(),
        tile_size,
        max_bytes_per_pixel,
        rayon::current_num_threads(),
    );
    map_cpu_frames(prepared, workers, |tile| {
        encode_prepared_lossless_j2k_cpu_tile(settings, tile, tile_size)
    })
}

fn encode_prepared_lossless_j2k_cpu_tile(
    settings: LosslessJ2kCpuBatchSettings,
    tile: &PreparedCpuRegion,
    tile_size: u32,
) -> Result<LosslessJ2kCpuBatchOutcome, Error> {
    let samples = lossless_j2k_samples_from_prepared_region(tile, tile_size)?;
    Ok(LosslessJ2kCpuBatchOutcome {
        encoded: encode::encode_lossless_cpu(
            samples,
            settings.transfer_syntax,
            settings.codec_validation,
            settings.j2k_decomposition_levels,
            settings.reversible_transform,
        ),
        profile: tile.profile,
        input_decode_duration: tile.input_decode_duration,
        compose_duration: tile.compose_duration,
    })
}

pub(super) fn prepare_cpu_input_lossless_j2k_tile(
    slide: &Slide,
    location: JpegBaselineFrameLocation,
    frame: OutputFrameRect,
    tile_size: u32,
    max_prepared_frame_bytes: u64,
) -> Result<PreparedCpuRegion, Error> {
    read_and_prepare_region(
        slide,
        CpuRegionReadRequest {
            location,
            frame,
            output_width: tile_size,
            output_height: tile_size,
            max_prepared_frame_bytes,
        },
    )
}

pub(super) fn lossless_j2k_samples_from_prepared_region(
    prepared: &PreparedCpuRegion,
    tile_size: u32,
) -> Result<J2kLosslessSamples<'_>, Error> {
    lossless_j2k_samples(&prepared.bytes, prepared.profile, tile_size, tile_size)
}

pub(super) fn lossless_j2k_samples(
    bytes: &[u8],
    profile: PixelProfile,
    width: u32,
    height: u32,
) -> Result<J2kLosslessSamples<'_>, Error> {
    J2kLosslessSamples::new(
        bytes,
        width,
        height,
        u16::from(profile.components),
        profile.bits_allocated as u8,
        false,
    )
    .map_err(|source| Error::Encode {
        message: source.to_string(),
    })
}

fn cpu_input_batch_worker_count(
    frame_count: usize,
    tile_size: u32,
    bytes_per_pixel: u64,
    rayon_threads: usize,
) -> usize {
    if frame_count <= 1 || rayon_threads <= 1 {
        return 1;
    }
    let tile_bytes = u64::from(tile_size)
        .saturating_mul(u64::from(tile_size))
        .saturating_mul(bytes_per_pixel.max(1));
    let memory_limited_workers = CPU_INPUT_BATCH_PARALLEL_MEMORY_BYTES
        .checked_div(tile_bytes)
        .unwrap_or(1)
        .max(1);
    let thread_limited_workers = rayon_threads.saturating_sub(1).max(1);
    frame_count
        .min(thread_limited_workers)
        .min(usize::try_from(memory_limited_workers).unwrap_or(usize::MAX))
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::cpu_batch::native_cpu_tile_requests;
    use wsi_rs::TileLayout;

    #[test]
    fn native_batch_retains_interior_tiles_when_a_boundary_needs_padding() {
        let level = wsi_rs::Level::new(
            (513, 512),
            1.0,
            TileLayout::Regular {
                tile_width: 512,
                tile_height: 512,
                tiles_across: 2,
                tiles_down: 1,
            },
        );
        let frames = [
            OutputFrameRect::new(0, 0, 512, 512),
            OutputFrameRect::new(512, 0, 1, 512),
        ];
        assert!(
            native_cpu_tile_requests(
                &level,
                JpegBaselineFrameLocation::first_series_level(0),
                &frames,
                512,
                512,
            )
            .is_some(),
            "the interior tile must retain the native batch route"
        );
    }

    #[test]
    fn native_cpu_tile_batch_requests_require_exact_source_tile_geometry() {
        let level = wsi_rs::Level::new(
            (2048, 1024),
            1.0,
            TileLayout::Regular {
                tile_width: 512,
                tile_height: 512,
                tiles_across: 4,
                tiles_down: 2,
            },
        );
        let frames = [
            LosslessJ2kCpuBatchFrame {
                x: 0,
                y: 0,
                width: 512,
                height: 512,
            },
            LosslessJ2kCpuBatchFrame {
                x: 512,
                y: 512,
                width: 512,
                height: 512,
            },
        ];
        let location = JpegBaselineFrameLocation::new(1, 2, 3, 4, 5, 6);

        let requests = native_cpu_tile_requests(&level, location, &frames, 512, 512)
            .expect("exact regular source tiles should use wsi_rs batch reads");

        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].1.scene.get(), 1);
        assert_eq!(requests[0].1.series.get(), 2);
        assert_eq!(requests[0].1.level.get(), 3);
        assert_eq!(
            requests[0].1.plane,
            wsi_rs::PlaneIdx::new(wsi_rs::PlaneSelection::new(4, 5, 6))
        );
        assert_eq!((requests[0].1.col, requests[0].1.row), (0, 0));
        assert_eq!((requests[1].1.col, requests[1].1.row), (1, 1));

        let edge = [LosslessJ2kCpuBatchFrame {
            x: 1536,
            y: 0,
            width: 128,
            height: 512,
        }];
        assert!(native_cpu_tile_requests(&level, location, &edge, 512, 512).is_none());
    }

    #[test]
    fn cpu_input_batch_workers_are_bounded_by_host_and_estimated_memory() {
        assert_eq!(cpu_input_batch_worker_count(1, 512, 3, 8), 1);
        assert_eq!(cpu_input_batch_worker_count(256, 512, 3, 1), 1);
        assert_eq!(cpu_input_batch_worker_count(256, 512, 3, 8), 7);
        assert_eq!(cpu_input_batch_worker_count(1024, 4096, 3, 16), 2);
    }

    #[test]
    fn prepared_cpu_region_builds_lossless_j2k_samples_from_profile() {
        let prepared = PreparedCpuRegion {
            bytes: vec![0; 2 * 2 * 3].into(),
            profile: PixelProfile {
                components: 3,
                bits_allocated: 8,
                photometric_interpretation: "RGB",
            },
            input_decode_duration: Duration::ZERO,
            compose_duration: Duration::ZERO,
        };

        let samples = lossless_j2k_samples_from_prepared_region(&prepared, 2).unwrap();

        assert_eq!(samples.data.len(), 12);
        assert_eq!(samples.width, 2);
        assert_eq!(samples.height, 2);
        assert_eq!(samples.components, 3);
        assert_eq!(samples.bit_depth, 8);
        assert!(!samples.signed);
    }
}
