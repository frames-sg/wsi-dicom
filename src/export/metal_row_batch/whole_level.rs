use std::time::{Duration, Instant};

use wsi_rs::output::metal::MetalDeviceTile;
use wsi_rs::Slide;

use super::super::jpeg_baseline::JpegBaselineFrameLocation;
use super::super::metal_compose::{MetalComposeTileRequest, MetalStripComposer, PackedMetalStrips};
use super::super::metal_input::{
    empty_metal_tile_run, MetalEncodedTileRun, MetalInputTileReader, MetalSourceTileKey,
    PendingMetalEncodedTileRun,
};
use super::{empty_pending_metal_tile_run, MetalTileGridBatchRequest};
use crate::encode::{
    DicomJ2kEncoder, PendingDicomJ2kMetalTileBatch, SubmittedDicomJ2kMetalTileBatch,
};
use crate::error::Error;
use crate::options::EncodeBackendPreference;
use crate::tile::{pixel_profile_from_device_format, PixelProfile};

#[derive(Debug, Clone, Copy)]
pub(in crate::export) struct WholeLevelStripLayout {
    pub(in crate::export) width: u32,
    pub(in crate::export) height: u32,
}

/// The source tiles under a batch, in row-major order.
struct WholeLevelSourceWindow {
    first_col: i64,
    first_row: i64,
    col_count: usize,
    keys: Vec<MetalSourceTileKey>,
}

/// A batch's output tiles, composed or still composing on the device.
struct WholeLevelComposedRun {
    profile: PixelProfile,
    composed_tiles: WholeLevelComposedTiles,
    input_decode_duration: Duration,
    compose_duration: Duration,
}

enum WholeLevelComposedTiles {
    Ready(Vec<MetalDeviceTile>),
    Pending(PendingDicomJ2kMetalTileBatch),
}

impl WholeLevelComposedTiles {
    fn submit(
        self,
        encoder: &mut DicomJ2kEncoder,
        tile_size: u32,
    ) -> Result<SubmittedDicomJ2kMetalTileBatch, Error> {
        match self {
            Self::Ready(tiles) => encoder.submit_metal_tiles_owned(tiles, tile_size, tile_size),
            Self::Pending(pending) => pending.submit(encoder, tile_size, tile_size),
        }
    }
}

/// Error text naming a batch as one row run or as a multi-row grid.
struct WholeLevelBatchMessages {
    batch_width_overflow: &'static str,
    empty_source_reason: &'static str,
    decode_subject: &'static str,
    returned_unit: &'static str,
    geometry_subject: &'static str,
    incomplete_cache_reason: &'static str,
    compose_alloc_reason: &'static str,
    missing_encode_message: &'static str,
}

const WHOLE_LEVEL_ROW_MESSAGES: WholeLevelBatchMessages = WholeLevelBatchMessages {
    batch_width_overflow: "tile batch width overflow",
    empty_source_reason: "Metal WholeLevel tile source batch is empty",
    decode_subject: "Metal WholeLevel tile batch",
    returned_unit: "tile(s)",
    geometry_subject: "Metal WholeLevel tile",
    incomplete_cache_reason: "Metal WholeLevel source tile cache returned incomplete row window",
    compose_alloc_reason: "Metal whole-level strip compose batch exceeds available memory",
    missing_encode_message:
        "requested JPEG 2000 Metal tile encode did not dispatch all required stages",
};

const WHOLE_LEVEL_GRID_MESSAGES: WholeLevelBatchMessages = WholeLevelBatchMessages {
    batch_width_overflow: "tile grid batch width overflow",
    empty_source_reason: "Metal WholeLevel tile grid source batch is empty",
    decode_subject: "Metal WholeLevel tile grid",
    returned_unit: "source tile(s)",
    geometry_subject: "Metal WholeLevel tile grid",
    incomplete_cache_reason: "Metal WholeLevel tile grid cache returned incomplete source window",
    compose_alloc_reason: "Metal whole-level compose batch exceeds available memory",
    missing_encode_message:
        "requested JPEG 2000 Metal tile grid encode did not dispatch all required stages",
};

fn unsupported(reason: &'static str) -> Error {
    Error::Unsupported {
        reason: reason.into(),
    }
}

/// The first source tile under `start` and how many cover `length` pixels.
fn source_tile_span(
    start: u64,
    length: u64,
    source_tile_size: u32,
    end_overflow_reason: &'static str,
) -> Result<(u64, u64), Error> {
    let source_tile_size = u64::from(source_tile_size);
    let first = start / source_tile_size;
    let end = start
        .checked_add(length)
        .ok_or_else(|| unsupported(end_overflow_reason))?;
    Ok((first, end.div_ceil(source_tile_size).saturating_sub(first)))
}

fn whole_level_source_window(
    location: JpegBaselineFrameLocation,
    (first_source_col, source_col_count): (u64, u64),
    (first_source_row, source_row_count): (u64, u64),
) -> Result<WholeLevelSourceWindow, Error> {
    let first_col = i64::try_from(first_source_col)
        .map_err(|_| unsupported("source tile column exceeds i64"))?;
    let first_row =
        i64::try_from(first_source_row).map_err(|_| unsupported("source tile row exceeds i64"))?;
    let col_count = usize::try_from(source_col_count)
        .map_err(|_| unsupported("source tile column count exceeds platform addressable memory"))?;
    let row_count = usize::try_from(source_row_count)
        .map_err(|_| unsupported("source tile row count exceeds platform addressable memory"))?;
    let tile_count = col_count
        .checked_mul(row_count)
        .ok_or_else(|| unsupported("source tile batch size overflow"))?;
    let position = |first: i64, offset: usize, overflow_reason: &'static str| {
        i64::try_from(offset)
            .ok()
            .and_then(|offset| first.checked_add(offset))
            .ok_or_else(|| unsupported(overflow_reason))
    };

    let mut keys = Vec::new();
    keys.try_reserve_exact(tile_count)
        .map_err(|_| unsupported("Metal whole-level source-key batch exceeds available memory"))?;
    for row_offset in 0..row_count {
        let row = position(first_row, row_offset, "source tile row overflow")?;
        for col_offset in 0..col_count {
            let col = position(first_col, col_offset, "source tile column overflow")?;
            keys.push(MetalSourceTileKey { location, col, row });
        }
    }

    Ok(WholeLevelSourceWindow {
        first_col,
        first_row,
        col_count,
        keys,
    })
}

/// Returns the window's source tiles, decoding those the cache lacks, and
/// the time spent decoding.
fn read_whole_level_source_tiles(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    strip_layout: WholeLevelStripLayout,
    source_window: &WholeLevelSourceWindow,
    messages: &WholeLevelBatchMessages,
) -> Result<(Vec<MetalDeviceTile>, Duration), Error> {
    let mut source_tiles = vec![None; source_window.keys.len()];
    let mut missing = Vec::new();
    let mut missing_requests = Vec::new();
    for (index, key) in source_window.keys.iter().copied().enumerate() {
        if let Some(tile) = metal_input.whole_level_cache.get(key) {
            source_tiles[index] = Some(tile);
        } else {
            missing.push((index, key));
            missing_requests.push(key.location.tile_request(key.col, key.row));
        }
    }

    let mut input_decode_duration = Duration::ZERO;
    if !missing_requests.is_empty() {
        let input_decode_started = Instant::now();
        let pixels = metal_input
            .read_source_tiles(slide, &missing_requests)
            .map_err(|err| Error::SlideRead {
                message: format!("{} decode failed: {err}", messages.decode_subject),
            })?;
        input_decode_duration = input_decode_started.elapsed();
        if pixels.len() != missing_requests.len() {
            return Err(Error::SlideRead {
                message: format!(
                    "{} returned {} {}, expected {}",
                    messages.decode_subject,
                    pixels.len(),
                    messages.returned_unit,
                    missing_requests.len()
                ),
            });
        }
        for ((index, key), tile) in missing.into_iter().zip(pixels) {
            if tile.width == 0
                || tile.height == 0
                || tile.width > strip_layout.width
                || tile.height > strip_layout.height
            {
                return Err(Error::Unsupported {
                    reason: format!(
                        "{} geometry changed: expected <= {}x{}, got {}x{}",
                        messages.geometry_subject,
                        strip_layout.width,
                        strip_layout.height,
                        tile.width,
                        tile.height
                    ),
                });
            }
            metal_input.whole_level_cache.insert(key, tile.clone())?;
            source_tiles[index] = Some(tile);
        }
    }

    let tiles = source_tiles
        .into_iter()
        .map(|tile| tile.ok_or_else(|| unsupported(messages.incomplete_cache_reason)))
        .collect::<Result<_, _>>()?;
    Ok((tiles, input_decode_duration))
}

/// Where each of the batch's output tiles reads the packed source tiles.
fn whole_level_compose_requests(
    batch: MetalTileGridBatchRequest,
    tile_count: usize,
    messages: &WholeLevelBatchMessages,
) -> Result<Vec<MetalComposeTileRequest>, Error> {
    let mut compose_requests = Vec::new();
    compose_requests
        .try_reserve_exact(tile_count)
        .map_err(|_| unsupported(messages.compose_alloc_reason))?;
    for index in 0..tile_count {
        let rect = batch.tile_rect(index)?;
        let src_origin_y = u32::try_from(rect.y)
            .map_err(|_| unsupported("Metal WholeLevel tile source y offset exceeds u32"))?;
        let src_origin_x = u32::try_from(rect.x)
            .map_err(|_| unsupported("Metal WholeLevel tile source x offset exceeds u32"))?;
        compose_requests.push(MetalComposeTileRequest {
            src_origin_x,
            src_origin_y,
            valid_width: rect.width,
            valid_height: rect.height,
            output_width: batch.tile_size,
            output_height: batch.tile_size,
        });
    }
    Ok(compose_requests)
}

fn compose_whole_level_tiles_for_encoder(
    composer: &MetalStripComposer,
    encoder: &mut DicomJ2kEncoder,
    packed: PackedMetalStrips,
    requests: &[MetalComposeTileRequest],
) -> Result<WholeLevelComposedTiles, Error> {
    if encoder
        .ensure_metal_session_for_command_queue(composer.device.clone(), composer.command_queue())?
    {
        return composer
            .submit_compose_tiles(packed, requests, composer.command_queue())
            .map(WholeLevelComposedTiles::Pending);
    }
    composer
        .compose_tiles(packed, requests)
        .map(WholeLevelComposedTiles::Ready)
}

/// Decodes the source tiles under the batch and composes its `tile_count`
/// output tiles from them. Returns the composition with those source tiles,
/// or `None` when no source tile lies under the batch.
fn compose_metal_whole_level_tiles(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    strip_layout: WholeLevelStripLayout,
    batch: MetalTileGridBatchRequest,
    tile_count: usize,
    messages: &WholeLevelBatchMessages,
) -> Result<Option<(WholeLevelComposedRun, Vec<MetalDeviceTile>)>, Error> {
    let tile_size = u64::from(batch.tile_size);
    let pixel_span = |tiles: usize, overflow_reason: &'static str| {
        u64::try_from(tiles)
            .ok()
            .and_then(|tiles| tiles.checked_mul(tile_size))
            .ok_or_else(|| unsupported(overflow_reason))
    };
    let x_start = batch
        .start_col
        .checked_mul(tile_size)
        .ok_or_else(|| unsupported("tile x offset overflow"))?;
    let y_start = batch
        .start_row
        .checked_mul(tile_size)
        .ok_or_else(|| unsupported("tile y offset overflow"))?;
    let requested_width = pixel_span(batch.tiles_across, messages.batch_width_overflow)?;
    let requested_height = pixel_span(batch.row_count, "tile grid batch height overflow")?;
    let batch_width = batch
        .matrix_columns
        .saturating_sub(x_start)
        .min(requested_width);
    let batch_height = batch
        .matrix_rows
        .saturating_sub(y_start)
        .min(requested_height);
    let source_window = whole_level_source_window(
        batch.location,
        source_tile_span(
            x_start,
            batch_width,
            strip_layout.width,
            "source tile x end overflow",
        )?,
        source_tile_span(
            y_start,
            batch_height,
            strip_layout.height,
            "source tile y end overflow",
        )?,
    )?;
    if source_window.keys.is_empty() {
        if metal_input.preference == EncodeBackendPreference::RequireDevice {
            return Err(unsupported(messages.empty_source_reason));
        }
        return Ok(None);
    }

    let (source_tiles, input_decode_duration) =
        read_whole_level_source_tiles(slide, metal_input, strip_layout, &source_window, messages)?;

    let compose_started = Instant::now();
    let composer = metal_input.strip_composer()?;
    let packed = composer.pack_tiles(
        &source_tiles,
        strip_layout,
        source_window.first_col,
        source_window.first_row,
        source_window.col_count,
    )?;
    let profile = pixel_profile_from_device_format(packed.format)?;
    let compose_requests = whole_level_compose_requests(batch, tile_count, messages)?;
    let composed_tiles =
        compose_whole_level_tiles_for_encoder(composer, j2k_encoder, packed, &compose_requests)?;
    let compose_duration = compose_started.elapsed();

    Ok(Some((
        WholeLevelComposedRun {
            profile,
            composed_tiles,
            input_decode_duration,
            compose_duration,
        },
        source_tiles,
    )))
}

impl WholeLevelComposedRun {
    fn submit(
        self,
        j2k_encoder: &mut DicomJ2kEncoder,
        batch: MetalTileGridBatchRequest,
        tile_count: usize,
        row_batch_target_tiles: Option<usize>,
        missing_encode_message: &'static str,
    ) -> Result<PendingMetalEncodedTileRun, Error> {
        Ok(PendingMetalEncodedTileRun {
            tile_profiles: vec![Some(self.profile); tile_count],
            submission: self.composed_tiles.submit(j2k_encoder, batch.tile_size)?,
            input_decode_duration: self.input_decode_duration,
            compose_duration: self.compose_duration,
            input_decode_batches: u64::from(self.input_decode_duration > Duration::ZERO),
            compose_batches: 1,
            row_batch_rows: batch.row_count,
            row_batch_target_tiles,
            missing_encode_message,
        })
    }
}

/// Composes and encodes one row run.
pub(super) fn encode_metal_whole_level_row(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    strip_layout: WholeLevelStripLayout,
    batch: MetalTileGridBatchRequest,
) -> Result<MetalEncodedTileRun, Error> {
    let messages = &WHOLE_LEVEL_ROW_MESSAGES;
    let tile_count = batch.tiles_across;
    // The row's source tiles stay resident until it is encoded.
    let Some((composed, _source_tiles)) = compose_metal_whole_level_tiles(
        slide,
        metal_input,
        j2k_encoder,
        strip_layout,
        batch,
        tile_count,
        messages,
    )?
    else {
        return Ok(empty_metal_tile_run(tile_count));
    };
    composed
        .submit(
            j2k_encoder,
            batch,
            tile_count,
            metal_input.row_batch_target_tiles,
            messages.missing_encode_message,
        )?
        .wait()
}

/// Composes a multi-row batch and submits it for encoding.
pub(super) fn submit_metal_whole_level_grid(
    slide: &Slide,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    strip_layout: WholeLevelStripLayout,
    batch: MetalTileGridBatchRequest,
) -> Result<PendingMetalEncodedTileRun, Error> {
    let messages = &WHOLE_LEVEL_GRID_MESSAGES;
    let tile_count = batch.tile_count("Metal WholeLevel tile grid batch size overflow")?;
    let Some((composed, source_tiles)) = compose_metal_whole_level_tiles(
        slide,
        metal_input,
        j2k_encoder,
        strip_layout,
        batch,
        tile_count,
        messages,
    )?
    else {
        return empty_pending_metal_tile_run(
            j2k_encoder,
            tile_count,
            batch.tile_size,
            batch.row_count,
            metal_input,
        );
    };
    // The composition retains what it reads; the batch may outlive this call.
    drop(source_tiles);
    composed.submit(
        j2k_encoder,
        batch,
        tile_count,
        metal_input.row_batch_target_tiles,
        messages.missing_encode_message,
    )
}
