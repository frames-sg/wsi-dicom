use std::time::Duration;

use wsi_rs::Slide;

use super::frame_region::{FrameRectOverflowReasons, OutputFrameRect};
use super::j2k_policy::{DEFAULT_METAL_ROW_BATCH_TARGET_TILES, WSI_DICOM_METAL_ROW_BATCH_ROWS_ENV};
use super::jobs::positive_usize_env;
use super::jpeg_baseline::JpegBaselineFrameLocation;
use super::metal_input::{
    empty_metal_tile_run, MetalEncodedRowRunKey, MetalEncodedTileRun, MetalInputTileReader,
    MetalInputTileRunRequest, PendingMetalEncodedTileRun,
};
use super::metal_route::{metal_tile_source, MetalTileSource};
use crate::encode::DicomJ2kEncoder;
use crate::error::Error;
use crate::writer::FrameGrid;

mod aligned;
mod whole_level;

pub(super) use whole_level::WholeLevelStripLayout;

use aligned::{submit_metal_aligned_tiles, ALIGNED_GRID_MESSAGES, ALIGNED_ROW_MESSAGES};
use whole_level::{encode_metal_whole_level_row, submit_metal_whole_level_grid};

/// A rectangle of output tiles encoded as one batch: `row_count` rows of
/// `tiles_across` tiles from grid position (`start_col`, `start_row`).
#[derive(Debug, Clone, Copy)]
struct MetalTileGridBatchRequest {
    location: JpegBaselineFrameLocation,
    start_row: u64,
    start_col: u64,
    tiles_across: usize,
    row_count: usize,
    matrix_columns: u64,
    matrix_rows: u64,
    tile_size: u32,
}

impl MetalTileGridBatchRequest {
    fn tile_count(self, overflow_reason: &'static str) -> Result<usize, Error> {
        self.tiles_across
            .checked_mul(self.row_count)
            .ok_or_else(|| Error::Unsupported {
                reason: overflow_reason.into(),
            })
    }

    /// The in-matrix part of the batch's `index`th tile in row-major order.
    fn tile_rect(self, index: usize) -> Result<OutputFrameRect, Error> {
        // A saturated position fails the overflow check of its pixel offset.
        let position = |start: u64, offset: usize| {
            start.saturating_add(u64::try_from(offset).unwrap_or(u64::MAX))
        };
        OutputFrameRect::clamped(
            position(self.start_col, index % self.tiles_across),
            position(self.start_row, index / self.tiles_across),
            FrameGrid {
                matrix_columns: self.matrix_columns,
                matrix_rows: self.matrix_rows,
                frame_columns: self.tile_size,
                frame_rows: self.tile_size,
            },
            FrameRectOverflowReasons {
                x: "tile x offset overflow",
                y: "tile y offset overflow",
            },
        )
    }
}

impl MetalInputTileRunRequest<'_> {
    fn is_full_row(self) -> bool {
        let tiles_across = self.matrix_columns.div_ceil(u64::from(self.tile_size));
        self.start_col == 0 && u64::try_from(self.tile_count).ok() == Some(tiles_across)
    }

    fn row_batch_rows(self, metal_input: &MetalInputTileReader) -> Result<usize, Error> {
        metal_row_batch_rows(
            self.row,
            self.complete_rows(metal_input),
            self.tile_count,
            metal_input.row_batch_rows,
            metal_input.row_batch_target_tiles,
        )
    }

    fn complete_rows(self, metal_input: &MetalInputTileReader) -> u64 {
        let rows = self.matrix_rows.div_ceil(u64::from(self.tile_size));
        // Partial final rows use the ordinary row executor with its exact count.
        metal_input.frame_limit.map_or(rows, |frames| {
            rows.min(
                frames
                    .checked_div(self.matrix_columns.div_ceil(u64::from(self.tile_size)))
                    .unwrap_or(0),
            )
        })
    }

    fn batch_request(self, start_row: u64, row_count: usize) -> MetalTileGridBatchRequest {
        MetalTileGridBatchRequest {
            location: self.location,
            start_row,
            start_col: self.start_col,
            tiles_across: self.tile_count,
            row_count,
            matrix_columns: self.matrix_columns,
            matrix_rows: self.matrix_rows,
            tile_size: self.tile_size,
        }
    }
}

pub(super) fn encode_metal_tile_row_run(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    source: MetalTileSource,
    request: MetalInputTileRunRequest<'_>,
) -> Result<MetalEncodedTileRun, Error> {
    let batch = request.batch_request(request.row, 1);
    match source {
        MetalTileSource::Aligned => submit_metal_aligned_tiles(
            slide,
            metal_input,
            j2k_encoder,
            batch,
            &ALIGNED_ROW_MESSAGES,
        )?
        .wait(),
        MetalTileSource::Composed(strip_layout) => {
            encode_metal_whole_level_row(slide, metal_input, j2k_encoder, strip_layout, batch)
        }
    }
}

/// Decodes and submits rows `start_row..start_row + row_count` of the
/// request's grid as one batch, or returns `None` when the level's layout
/// cannot supply them.
fn try_submit_metal_tile_grid_batch(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    request: MetalInputTileRunRequest<'_>,
    start_row: u64,
    row_count: usize,
) -> Result<Option<PendingMetalEncodedTileRun>, Error> {
    let Some(source) = metal_tile_source(request.level, request.tile_size) else {
        return Ok(None);
    };
    let batch = request.batch_request(start_row, row_count);
    match source {
        MetalTileSource::Aligned => submit_metal_aligned_tiles(
            slide,
            metal_input,
            j2k_encoder,
            batch,
            &ALIGNED_GRID_MESSAGES,
        ),
        MetalTileSource::Composed(strip_layout) => {
            submit_metal_whole_level_grid(slide, metal_input, j2k_encoder, strip_layout, batch)
        }
    }
    .map(Some)
}

fn try_encode_metal_input_tile_grid_run(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    request: MetalInputTileRunRequest<'_>,
) -> Result<Option<MetalEncodedTileRun>, Error> {
    if !request.is_full_row() || metal_input.sparse_frames {
        return Ok(None);
    }
    let row_count = request.row_batch_rows(metal_input)?;
    if row_count <= 1 {
        return Ok(None);
    }
    let Some(pending) = try_submit_metal_tile_grid_batch(
        slide,
        metal_input,
        j2k_encoder,
        request,
        request.row,
        row_count,
    )?
    else {
        return Ok(None);
    };
    let grid_run = pending.wait()?;
    Ok(Some(cache_split_metal_grid_run(
        metal_input,
        request.row_run_key(),
        grid_run,
        row_count,
    )?))
}

/// Encodes the request's row as the first row of a multi-row batch, keeping
/// up to the reader's pipeline depth of later batches submitted. Returns
/// `None` when the row has to be encoded on its own.
pub(super) fn try_encode_metal_input_tile_grid_pipeline_run(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    request: MetalInputTileRunRequest<'_>,
) -> Result<Option<MetalEncodedTileRun>, Error> {
    if !request.is_full_row() || metal_input.sparse_frames {
        return Ok(None);
    }
    if metal_input.pipeline_depth <= 1 {
        return try_encode_metal_input_tile_grid_run(slide, metal_input, j2k_encoder, request);
    }

    let tiles_down = request.complete_rows(metal_input);
    if metal_input
        .next_grid_pipeline_row
        .is_none_or(|next| next < request.row)
    {
        metal_input.next_grid_pipeline_row = Some(request.row);
    }

    while metal_input.pending_encoded_grid_runs.len() < metal_input.pipeline_depth {
        let Some(submit_row) = metal_input.next_grid_pipeline_row else {
            break;
        };
        if submit_row >= tiles_down {
            break;
        }
        let row_count = metal_row_batch_rows(
            submit_row,
            tiles_down,
            request.tile_count,
            metal_input.row_batch_rows,
            metal_input.row_batch_target_tiles,
        )?;
        if row_count <= 1 {
            break;
        }
        let submit_key = MetalEncodedRowRunKey {
            row: submit_row,
            ..request.row_run_key()
        };
        if metal_input
            .pending_encoded_grid_runs
            .contains_key(&submit_key)
            || metal_input.encoded_row_runs.contains_key(&submit_key)
        {
            metal_input.next_grid_pipeline_row =
                Some(next_metal_grid_pipeline_row(submit_row, row_count)?);
            continue;
        }
        let Some(run) = try_submit_metal_tile_grid_batch(
            slide,
            metal_input,
            j2k_encoder,
            request,
            submit_row,
            row_count,
        )?
        else {
            break;
        };
        metal_input
            .pending_encoded_grid_runs
            .insert(submit_key, run);
        metal_input.next_grid_pipeline_row =
            Some(next_metal_grid_pipeline_row(submit_row, row_count)?);
    }

    let first_row_key = request.row_run_key();
    let Some(pending) = metal_input.pending_encoded_grid_runs.remove(&first_row_key) else {
        return Ok(None);
    };
    let row_count = pending.row_batch_rows;
    let grid_run = pending.wait()?;
    Ok(Some(cache_split_metal_grid_run(
        metal_input,
        first_row_key,
        grid_run,
        row_count,
    )?))
}

fn next_metal_grid_pipeline_row(row: u64, row_count: usize) -> Result<u64, Error> {
    row.checked_add(u64::try_from(row_count).map_err(|_| Error::Unsupported {
        reason: "Metal row batch pipeline row count exceeds u64".into(),
    })?)
    .ok_or_else(|| Error::Unsupported {
        reason: "Metal row batch pipeline row overflow".into(),
    })
}

fn metal_row_batch_rows(
    row: u64,
    tiles_down: u64,
    tiles_across: usize,
    configured_rows: Option<usize>,
    configured_target_tiles: Option<usize>,
) -> Result<usize, Error> {
    if tiles_across == 0 || row >= tiles_down {
        return Ok(1);
    }
    let requested = if let Some(rows) = configured_rows {
        rows
    } else if let Some(target_tiles) = configured_target_tiles {
        target_tiles.div_ceil(tiles_across)
    } else if let Some(rows) = positive_usize_env(WSI_DICOM_METAL_ROW_BATCH_ROWS_ENV)? {
        rows
    } else {
        DEFAULT_METAL_ROW_BATCH_TARGET_TILES.div_ceil(tiles_across)
    }
    .max(1);
    let remaining_rows = usize::try_from(tiles_down - row).map_err(|_| Error::Unsupported {
        reason: "remaining tile rows exceed platform addressable memory".into(),
    })?;
    Ok(requested.min(remaining_rows))
}

/// Splits a multi-row batch into its rows: returns the first, which carries
/// the batch's timings and counters, and caches the others under their keys.
fn cache_split_metal_grid_run(
    metal_input: &mut MetalInputTileReader,
    first_row_key: MetalEncodedRowRunKey,
    mut grid_run: MetalEncodedTileRun,
    row_count: usize,
) -> Result<MetalEncodedTileRun, Error> {
    let tiles_per_row = first_row_key.tile_count;
    let expected_tiles =
        tiles_per_row
            .checked_mul(row_count)
            .ok_or_else(|| Error::Unsupported {
                reason: "Metal row batch tile count overflow".into(),
            })?;
    if grid_run.tiles.len() != expected_tiles {
        return Err(Error::Encode {
            message: format!(
                "Metal row batch produced {} tile(s), expected {expected_tiles}",
                grid_run.tiles.len()
            ),
        });
    }

    let used_gpu_input = grid_run.used_gpu_input;
    let mut tiles = std::mem::take(&mut grid_run.tiles).into_iter();
    let first = MetalEncodedTileRun {
        tiles: tiles.by_ref().take(tiles_per_row).collect(),
        row_batch_rows: row_count,
        ..grid_run
    };
    for offset in 1..row_count {
        let row = u64::try_from(offset)
            .ok()
            .and_then(|offset| first_row_key.row.checked_add(offset))
            .ok_or_else(|| Error::Unsupported {
                reason: "Metal row batch cache row overflow".into(),
            })?;
        metal_input.encoded_row_runs.insert(
            MetalEncodedRowRunKey {
                row,
                ..first_row_key
            },
            MetalEncodedTileRun {
                used_gpu_input,
                tiles: tiles.by_ref().take(tiles_per_row).collect(),
                ..empty_metal_tile_run(0)
            },
        );
    }

    Ok(first)
}

fn empty_pending_metal_tile_run(
    j2k_encoder: &mut DicomJ2kEncoder,
    tile_count: usize,
    tile_size: u32,
    row_batch_rows: usize,
    metal_input: &MetalInputTileReader,
) -> Result<PendingMetalEncodedTileRun, Error> {
    Ok(PendingMetalEncodedTileRun {
        tile_profiles: (0..tile_count).map(|_| None).collect(),
        submission: j2k_encoder.submit_metal_tiles_owned(Vec::new(), tile_size, tile_size)?,
        input_decode_duration: Duration::ZERO,
        compose_duration: Duration::ZERO,
        input_decode_batches: 0,
        compose_batches: 0,
        row_batch_rows,
        row_batch_target_tiles: metal_input.row_batch_target_tiles,
        missing_encode_message: ALIGNED_ROW_MESSAGES.missing_encode_message,
    })
}

#[cfg(test)]
mod tests;
