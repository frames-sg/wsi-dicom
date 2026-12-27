use std::time::Duration;

use wsi_rs::Slide;

use super::super::metal_route::metal_tile_source;
use super::super::metal_row_batch::{
    encode_metal_tile_row_run, try_encode_metal_input_tile_grid_pipeline_run,
};
use super::{MetalEncodedTileRun, MetalInputTileReader, MetalInputTileRunRequest};
use crate::encode::{self, DicomJ2kEncoder};
use crate::error::Error;
use crate::options::EncodeBackendPreference;
use crate::routing::level_is_synthetic_downsample;

pub(in crate::export) fn try_encode_metal_input_tile_run(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    request: MetalInputTileRunRequest<'_>,
) -> Result<MetalEncodedTileRun, Error> {
    // Long NDPI exports create thousands of autoreleased Metal/ObjC temporaries.
    // Drain them per run so later rows do not encode zero-filled composed buffers.
    let frame_limit = metal_input.frame_limit;
    let result = objc2::rc::autoreleasepool(|_| {
        if !metal_input.enabled() {
            return Ok(empty_metal_tile_run(request.tile_count));
        }
        if let Some(run) = super::canonical_source::try_encode_canonical_source(
            slide,
            metal_input,
            j2k_encoder,
            request,
        )? {
            return Ok(run);
        }
        if let Some(cached) = metal_input.encoded_row_runs.remove(&request.row_run_key()) {
            return Ok(cached);
        }
        if level_is_synthetic_downsample(
            slide,
            request.location.scene_idx,
            request.location.series_idx,
            request.location.level_idx,
        )? {
            return Ok(empty_metal_tile_run(request.tile_count));
        }

        if let Some(run) =
            try_encode_metal_input_tile_grid_pipeline_run(slide, metal_input, j2k_encoder, request)?
        {
            return Ok(run);
        }

        match metal_tile_source(request.level, request.tile_size) {
            Some(source) => {
                encode_metal_tile_row_run(slide, metal_input, j2k_encoder, source, request)
            }
            None if metal_input.preference == EncodeBackendPreference::RequireDevice => {
                Err(Error::Unsupported {
                    reason:
                        "requested Metal input tile decode requires a DICOM tile grid that can be sourced from aligned wsi-rs tiles, regular tiled composition, or WholeLevel strip tiles"
                            .into(),
                })
            }
            None => Ok(empty_metal_tile_run(request.tile_count)),
        }
    });
    metal_input.frame_limit = frame_limit;
    result
}

pub(in crate::export) fn empty_metal_tile_run(tile_count: usize) -> MetalEncodedTileRun {
    MetalEncodedTileRun {
        used_gpu_input: true,
        tiles: (0..tile_count).map(|_| None).collect(),
        input_decode_duration: Duration::ZERO,
        compose_duration: Duration::ZERO,
        input_decode_batches: 0,
        compose_batches: 0,
        encode_batches: 0,
        gpu_encode_stats: encode::DicomJ2kGpuEncodeBatchStats::default(),
        row_batch_rows: 0,
        row_batch_target_tiles: None,
    }
}
