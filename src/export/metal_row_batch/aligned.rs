use std::time::{Duration, Instant};

use wsi_rs::{Slide, TileRequest};

use super::super::metal_input::{MetalInputTileReader, PendingMetalEncodedTileRun};
use super::MetalTileGridBatchRequest;
use crate::encode::DicomJ2kEncoder;
use crate::error::{allocation_error, Error};
use crate::tile::pixel_profile_from_wsi_device_format;

/// Error text naming a batch as one row run or as a multi-row grid.
pub(super) struct AlignedBatchMessages {
    request_alloc_reason: &'static str,
    decode_subject: &'static str,
    geometry_subject: &'static str,
    pub(super) missing_encode_message: &'static str,
}

pub(super) const ALIGNED_ROW_MESSAGES: AlignedBatchMessages = AlignedBatchMessages {
    request_alloc_reason: "Metal aligned row request batch exceeds available memory",
    decode_subject: "Metal input tile batch",
    geometry_subject: "Metal input tile",
    missing_encode_message:
        "requested JPEG 2000 Metal tile encode did not dispatch all required stages",
};

pub(super) const ALIGNED_GRID_MESSAGES: AlignedBatchMessages = AlignedBatchMessages {
    request_alloc_reason: "Metal aligned grid request batch exceeds available memory",
    decode_subject: "Metal input tile grid",
    geometry_subject: "Metal input tile grid",
    missing_encode_message:
        "requested JPEG 2000 Metal tile grid encode did not dispatch all required stages",
};

/// Requests for the source tiles at the batch's grid positions, row-major.
fn aligned_tile_requests(
    batch: MetalTileGridBatchRequest,
    messages: &AlignedBatchMessages,
) -> Result<Vec<TileRequest>, Error> {
    let tile_count = batch.tile_count("Metal aligned tile grid batch size overflow")?;
    let start_row = i64::try_from(batch.start_row).map_err(|_| Error::Unsupported {
        reason: "tile row exceeds i64".into(),
    })?;
    let start_col = i64::try_from(batch.start_col).map_err(|_| Error::Unsupported {
        reason: "tile column exceeds i64".into(),
    })?;
    let position = |start: i64, offset: usize, overflow_reason: &'static str| {
        i64::try_from(offset)
            .ok()
            .and_then(|offset| start.checked_add(offset))
            .ok_or_else(|| Error::Unsupported {
                reason: overflow_reason.into(),
            })
    };
    let mut requests = Vec::new();
    requests
        .try_reserve_exact(tile_count)
        .map_err(allocation_error(messages.request_alloc_reason))?;
    for row_offset in 0..batch.row_count {
        let row = position(start_row, row_offset, "tile row overflow")?;
        for col_offset in 0..batch.tiles_across {
            let col = position(start_col, col_offset, "tile column overflow")?;
            requests.push(batch.location.tile_request(col, row));
        }
    }
    Ok(requests)
}

/// Decodes the batch's source tiles on the device, each of which is one
/// output tile, and submits them for encoding.
pub(super) fn submit_metal_aligned_tiles(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    batch: MetalTileGridBatchRequest,
    messages: &AlignedBatchMessages,
) -> Result<PendingMetalEncodedTileRun, Error> {
    let requests = aligned_tile_requests(batch, messages)?;

    let input_decode_started = Instant::now();
    let tiles = metal_input
        .read_source_tiles(slide, &requests)
        .map_err(|err| Error::SlideRead {
            message: format!("{} decode failed: {err}", messages.decode_subject),
        })?;
    let input_decode_duration = input_decode_started.elapsed();

    if tiles.len() != requests.len() {
        return Err(Error::SlideRead {
            message: format!(
                "{} returned {} tile(s), expected {}",
                messages.decode_subject,
                tiles.len(),
                requests.len()
            ),
        });
    }

    let mut tile_profiles = Vec::new();
    tile_profiles
        .try_reserve_exact(tiles.len())
        .map_err(allocation_error(
            "Metal tile profile batch exceeds available memory",
        ))?;
    for (index, tile) in tiles.iter().enumerate() {
        let expected = batch.tile_rect(index)?;
        if tile.width != expected.width || tile.height != expected.height {
            return Err(Error::Unsupported {
                reason: format!(
                    "{} geometry changed: expected {}x{}, got {}x{}",
                    messages.geometry_subject,
                    expected.width,
                    expected.height,
                    tile.width,
                    tile.height
                ),
            });
        }
        tile_profiles.push(Some(pixel_profile_from_wsi_device_format(tile.format)?));
    }

    let submission =
        j2k_encoder.submit_metal_tiles_owned(tiles, batch.tile_size, batch.tile_size)?;
    Ok(PendingMetalEncodedTileRun {
        tile_profiles,
        submission,
        input_decode_duration,
        compose_duration: Duration::ZERO,
        input_decode_batches: 1,
        compose_batches: 0,
        row_batch_rows: batch.row_count,
        row_batch_target_tiles: metal_input.row_batch_target_tiles,
        missing_encode_message: messages.missing_encode_message,
    })
}
