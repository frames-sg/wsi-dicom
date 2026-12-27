//! Bounded decoded-frame storage and CPU execution within the export pool.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use wsi_rs::{
    LevelIdx, PlaneSelection, RegionRequest, SceneId, SeriesId, Slide, TileLayout, TileRequest,
};

use super::frame_region::{FrameLocation, OutputFrameRect, PreparedCpuRegion};
use crate::tile::prepare_tile_samples_with_limit;
use crate::Error;

const PREPARED_BATCH_MEMORY_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct CpuRegionReadRequest {
    pub(super) location: FrameLocation,
    pub(super) frame: OutputFrameRect,
    pub(super) output_width: u32,
    pub(super) output_height: u32,
    pub(super) max_prepared_frame_bytes: u64,
}

pub(super) fn frame_batch_len(width: u32, height: u32) -> usize {
    // An accepted source can be RGBA16 (8 B/px). Allow both decoded input and
    // prepared output to coexist. Codec scratch is owned by the codec itself.
    let working_bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(16);
    let memory_frames = PREPARED_BATCH_MEMORY_BYTES / working_bytes.max(1);
    usize::try_from(memory_frames)
        .unwrap_or(usize::MAX)
        .max(1)
        .min(rayon::current_num_threads().saturating_mul(4).max(1))
}

/// Map complete output frames to storage-native tiles without changing their
/// pixels. Boundary frames and composed layouts stay on the region path.
pub(super) fn native_cpu_tile_requests(
    level: &wsi_rs::Level,
    location: FrameLocation,
    frames: &[OutputFrameRect],
    output_width: u32,
    output_height: u32,
) -> Option<Vec<(usize, TileRequest)>> {
    if frames.is_empty() {
        return Some(Vec::new());
    }
    let (tile_width, tile_height, tiles_across, tiles_down) = match &level.tile_layout {
        TileLayout::Regular {
            tile_width,
            tile_height,
            tiles_across,
            tiles_down,
        } => (*tile_width, *tile_height, *tiles_across, *tiles_down),
        TileLayout::WholeLevel { .. } | TileLayout::Irregular { .. } | _ => return None,
    };
    if tile_width == 0
        || tile_height == 0
        || tile_width != output_width
        || tile_height != output_height
    {
        return None;
    }
    let tile_width_u64 = u64::from(tile_width);
    let tile_height_u64 = u64::from(tile_height);
    let requests = frames
        .iter()
        .enumerate()
        .filter_map(|(index, frame)| {
            if frame.width != output_width
                || frame.height != output_height
                || frame.x % tile_width_u64 != 0
                || frame.y % tile_height_u64 != 0
            {
                return None;
            }
            let col = frame.x / tile_width_u64;
            let row = frame.y / tile_height_u64;
            if col >= tiles_across || row >= tiles_down {
                return None;
            }
            Some((
                index,
                location.tile_request(i64::try_from(col).ok()?, i64::try_from(row).ok()?),
            ))
        })
        .collect::<Vec<_>>();
    (!requests.is_empty()).then_some(requests)
}

/// Decode a bounded storage-native batch and convert every tile to the same
/// prepared representation used by the region fallback.
fn prepare_native_cpu_input_batch(
    slide: &Slide,
    requests: &[TileRequest],
    output_width: u32,
    output_height: u32,
    max_prepared_frame_bytes: u64,
) -> Result<Vec<PreparedCpuRegion>, Error> {
    let input_decode_started = Instant::now();
    let tiles = slide
        .read_tiles(requests)
        .map_err(|source| Error::SlideRead {
            message: source.to_string(),
        })?;
    let input_decode_duration = input_decode_started.elapsed();
    if tiles.len() != requests.len() {
        return Err(Error::SlideRead {
            message: format!(
                "wsi-rs read_tiles returned {} tile(s), expected {}",
                tiles.len(),
                requests.len()
            ),
        });
    }
    let max_prepared_frame_bytes =
        usize::try_from(max_prepared_frame_bytes).map_err(|_| Error::UnsupportedPixelData {
            reason: "max_prepared_frame_bytes exceeds platform addressable memory".into(),
        })?;

    tiles
        .into_iter()
        .enumerate()
        .map(|(idx, tile)| {
            let compose_started = Instant::now();
            let prepared = prepare_tile_samples_with_limit(
                &tile,
                output_width,
                output_height,
                max_prepared_frame_bytes,
            )?;
            Ok(PreparedCpuRegion {
                bytes: prepared.bytes,
                profile: prepared.profile,
                input_decode_duration: if idx == 0 {
                    input_decode_duration
                } else {
                    Duration::ZERO
                },
                compose_duration: compose_started.elapsed(),
            })
        })
        .collect()
}

/// Prepare a bounded frame batch, using one native tile batch for exact
/// storage-aligned frames and the region compositor for the remainder.
pub(super) fn prepare_cpu_input_batch(
    slide: &Slide,
    level: &wsi_rs::Level,
    location: FrameLocation,
    frames: &[OutputFrameRect],
    output_width: u32,
    output_height: u32,
    max_prepared_frame_bytes: u64,
) -> Result<Vec<PreparedCpuRegion>, Error> {
    let requests = native_cpu_tile_requests(level, location, frames, output_width, output_height);
    prepare_cpu_input_batch_with_requests(
        slide,
        location,
        frames,
        output_width,
        output_height,
        max_prepared_frame_bytes,
        requests.unwrap_or_default(),
    )
}

pub(super) fn prepare_cpu_input_batch_with_requests(
    slide: &Slide,
    location: FrameLocation,
    frames: &[OutputFrameRect],
    output_width: u32,
    output_height: u32,
    max_prepared_frame_bytes: u64,
    indexed_requests: Vec<(usize, TileRequest)>,
) -> Result<Vec<PreparedCpuRegion>, Error> {
    let mut prepared: Vec<Option<PreparedCpuRegion>> = (0..frames.len()).map(|_| None).collect();
    if !indexed_requests.is_empty() {
        let (indices, requests): (Vec<_>, Vec<_>) = indexed_requests.into_iter().unzip();
        let native = prepare_native_cpu_input_batch(
            slide,
            &requests,
            output_width,
            output_height,
            max_prepared_frame_bytes,
        )?;
        super::scatter_indexed_results(&mut prepared, indices.into_iter().zip(native))?;
    }
    let indices = prepared
        .iter()
        .enumerate()
        .filter_map(|(idx, frame)| frame.is_none().then_some(idx))
        .collect::<Vec<_>>();
    let fallback = map_cpu_frames(&indices, rayon::current_num_threads(), |&idx| {
        read_and_prepare_region(
            slide,
            CpuRegionReadRequest {
                location,
                frame: frames[idx],
                output_width,
                output_height,
                max_prepared_frame_bytes,
            },
        )
    })?;
    super::scatter_indexed_results(&mut prepared, indices.into_iter().zip(fallback))?;
    prepared
        .into_iter()
        .map(|prepared| {
            prepared.ok_or_else(|| Error::Encode {
                message: "CPU batch is missing a prepared frame".into(),
            })
        })
        .collect()
}

pub(super) fn read_and_prepare_region(
    slide: &Slide,
    request: CpuRegionReadRequest,
) -> Result<PreparedCpuRegion, Error> {
    let input_decode_started = Instant::now();
    let region = slide
        .read_region(
            &RegionRequest::new(
                SceneId::new(request.location.scene_idx),
                SeriesId::new(request.location.series_idx),
                LevelIdx::new(request.location.level_idx),
                (request.frame.x as i64, request.frame.y as i64),
                (request.frame.width, request.frame.height),
            )
            .with_plane(PlaneSelection::new(
                request.location.z,
                request.location.c,
                request.location.t,
            )),
        )
        .map_err(|source| Error::SlideRead {
            message: source.to_string(),
        })?;
    let input_decode_duration = input_decode_started.elapsed();

    let compose_started = Instant::now();
    let max_prepared_frame_bytes =
        usize::try_from(request.max_prepared_frame_bytes).map_err(|_| {
            Error::UnsupportedPixelData {
                reason: "max_prepared_frame_bytes exceeds platform addressable memory".into(),
            }
        })?;
    let prepared = prepare_tile_samples_with_limit(
        &region,
        request.output_width,
        request.output_height,
        max_prepared_frame_bytes,
    )?;
    Ok(PreparedCpuRegion {
        bytes: prepared.bytes,
        profile: prepared.profile,
        input_decode_duration,
        compose_duration: compose_started.elapsed(),
    })
}

pub(super) fn map_cpu_frames<T: Sync, R: Send>(
    frames: &[T],
    workers: usize,
    operation: impl Fn(&T) -> Result<R, Error> + Sync + Send,
) -> Result<Vec<R>, Error> {
    let workers = workers.clamp(1, frames.len().max(1));
    if workers == 1 {
        return frames.iter().map(&operation).collect();
    }
    // At most `workers` tasks exist, including when the surrounding Rayon pool
    // has more threads than this batch permits. Each task claims the next
    // unprocessed frame, so a costly frame (dense tissue) delays only its own
    // worker instead of every frame statically assigned behind it.
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let completed = (0..workers)
        .into_par_iter()
        .with_max_len(1)
        .map(|_| {
            let mut completed = Vec::new();
            while !failed.load(Ordering::Relaxed) {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(frame) = frames.get(index) else {
                    break;
                };
                let result = operation(frame);
                if result.is_err() {
                    failed.store(true, Ordering::Relaxed);
                }
                completed.push((index, result));
            }
            completed
        })
        .collect::<Vec<_>>();
    let mut slots: Vec<Option<Result<R, Error>>> = (0..frames.len()).map(|_| None).collect();
    for (index, result) in completed.into_iter().flatten() {
        slots[index] = Some(result);
    }
    // Frames are claimed in order, so every unclaimed frame follows a failure
    // and the first error in frame order is reported, as with serial mapping.
    slots
        .into_iter()
        .map(|slot| {
            slot.unwrap_or_else(|| {
                Err(Error::Encode {
                    message: "CPU frame batch stopped after an earlier frame failed".into(),
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_frame_does_not_hold_back_frames_queued_behind_it() {
        // Frame 0 finishes only after every other frame has. With fixed chunks
        // the frames sharing its chunk could never start, so it would time out.
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let input: Vec<usize> = (0..8).collect();
        let finished = AtomicUsize::new(0);
        let output = pool
            .install(|| {
                map_cpu_frames(&input, 2, |&value| {
                    if value == 0 {
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(10);
                        while finished.load(Ordering::SeqCst) < input.len() - 1 {
                            if std::time::Instant::now() > deadline {
                                return Err(Error::Encode {
                                    message: "frames behind the slow frame never ran".into(),
                                });
                            }
                            std::thread::yield_now();
                        }
                    } else {
                        finished.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok(value * 2)
                })
            })
            .unwrap();
        assert_eq!(output, (0..8).map(|value| value * 2).collect::<Vec<_>>());
    }

    #[test]
    fn the_first_failure_in_frame_order_is_reported() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let input: Vec<usize> = (0..64).collect();
        let err = pool
            .install(|| {
                map_cpu_frames(&input, 4, |&value| {
                    if value == 5 || value == 40 {
                        Err(Error::Encode {
                            message: format!("frame {value} failed"),
                        })
                    } else {
                        Ok(value)
                    }
                })
            })
            .unwrap_err();
        assert!(err.to_string().contains("frame 5 failed"), "{err}");
    }

    #[test]
    fn execution_obeys_worker_limit_and_preserves_frame_order() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(8)
            .build()
            .unwrap();
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let input: Vec<_> = (0..32).collect();
        let output = pool
            .install(|| {
                map_cpu_frames(&input, 2, |value| {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(current, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(value * 3)
                })
            })
            .unwrap();
        assert!(peak.load(Ordering::SeqCst) <= 2);
        assert_eq!(
            output,
            input.iter().map(|value| value * 3).collect::<Vec<_>>()
        );
    }
}
