use std::time::{Duration, Instant};

use wsi_rs::{Compression, NotAddressableReason, Slide, TileLocation, TileRequest};

use super::jpeg_baseline::{
    encode_jpeg_baseline_metal_device_tile_batch, JpegBaselineFallbackFrame,
    JpegBaselineMetalEncodedRun,
};
use super::jpeg_baseline_pipeline::{
    JpegBaselineCpuEncodeSettings, JpegBaselineFallbackBatchRequest,
};
use super::metal_input::MetalInputTileReader;
use super::metal_route::output_frame_maps_to_wsi_rs_tile;
use crate::error::{allocation_error, Error};
use crate::options::EncodeBackendPreference;

/// Whether the JPEG Baseline device route may take a run of frames.
///
/// Its encoder takes only tiles decoded on the device, so without source
/// device decode the route does not exist and the frames belong to the CPU.
/// `RequireDevice` is admitted regardless: it has no CPU route, and the
/// reader's refusal names the missing opt-in.
pub(super) fn jpeg_baseline_auto_allows_metal_batch(
    preference: EncodeBackendPreference,
    frame_columns: u32,
    frame_rows: u32,
    frame_count: usize,
    source_device_decode: bool,
) -> bool {
    match preference {
        EncodeBackendPreference::CpuOnly => false,
        EncodeBackendPreference::RequireDevice => frame_count > 0,
        EncodeBackendPreference::PreferDevice => source_device_decode && frame_count > 0,
        EncodeBackendPreference::Auto => {
            source_device_decode && frame_columns == frame_rows && frame_count >= 4
        }
    }
}

/// The deepest level whose codestream windows the device decodes.
///
/// wsi-rs's device decode reduces a codestream at most three times, and a raw
/// codestream level's index is its reduction count. wsi-rs refuses the device
/// read of a deeper level and names the CPU as its decoder.
const DEVICE_CODESTREAM_WINDOW_MAX_LEVEL: u32 = 3;

/// Whether the slide's index shows every tile of `requests` as one the device
/// decodes: stored as JPEG 2000, or a window of one codestream no deeper than
/// [`DEVICE_CODESTREAM_WINDOW_MAX_LEVEL`], which is how wsi-rs serves a raw
/// JPEG 2000 file. wsi-rs decodes nothing else on the device.
///
/// One refused read is not caught. wsi-rs also reports an NDPI level whose
/// JPEG cannot be framed as a codestream window, and the index gives a window
/// no codec, so this admits that level's run at the same depths and its
/// device read fails. Telling the two apart needs a per-tile device-decode
/// capability from wsi-rs.
///
/// A tile the index cannot place counts as undecodable. The CPU route then
/// reads it and reports a failed read itself.
fn device_decodes_source_tiles(slide: &Slide, requests: &[TileRequest]) -> bool {
    requests
        .iter()
        .all(|request| match slide.tile_location(request) {
            Ok(TileLocation::Stored(stored)) => stored.units().iter().all(|unit| {
                matches!(
                    unit.codec().compression(),
                    Compression::Jp2kRgb | Compression::Jp2kYcbcr
                )
            }),
            Ok(TileLocation::NotAddressable(NotAddressableReason::CodestreamWindow)) => {
                request.level.get() <= DEVICE_CODESTREAM_WINDOW_MAX_LEVEL
            }
            _ => false,
        })
}

pub(super) fn try_encode_jpeg_baseline_metal_input_tile_run(
    request: JpegBaselineFallbackBatchRequest<'_>,
    metal_input: &mut MetalInputTileReader,
) -> Result<JpegBaselineMetalEncodedRun, Error> {
    let JpegBaselineFallbackBatchRequest {
        slide,
        level,
        location,
        row,
        frames,
        settings,
        ..
    } = request;
    let JpegBaselineCpuEncodeSettings {
        frame_columns,
        frame_rows,
        jpeg_quality,
        optimize_huffman,
        max_prepared_frame_bytes,
    } = settings;
    objc2::rc::autoreleasepool(|_| {
        // The Metal encoder writes standard Annex K tables, so optimized
        // Huffman frames go to the CPU. `ExportOptions::validate` rejects
        // RequireDevice with optimized tables.
        if optimize_huffman
            || !jpeg_baseline_auto_allows_metal_batch(
                metal_input.preference,
                frame_columns,
                frame_rows,
                frames.len(),
                metal_input.source_device_decode,
            )
        {
            return Ok(JpegBaselineMetalEncodedRun::empty(
                frames.len(),
                Duration::ZERO,
            ));
        }
        if !output_frame_maps_to_wsi_rs_tile(level, frame_columns, frame_rows) {
            if metal_input.preference == EncodeBackendPreference::RequireDevice {
                return Err(Error::Unsupported {
                    reason:
                        "requested JPEG Baseline Metal fallback requires the DICOM frame grid to align with wsi-rs source tiles"
                            .into(),
                });
            }
            return Ok(JpegBaselineMetalEncodedRun::empty(
                frames.len(),
                Duration::ZERO,
            ));
        }

        let row_i64 = i64::try_from(row).map_err(|_| Error::Unsupported {
            reason: "JPEG Baseline Metal tile row exceeds i64".into(),
        })?;
        let mut requests = Vec::new();
        requests
            .try_reserve_exact(frames.len())
            .map_err(allocation_error(
                "JPEG Baseline Metal request batch exceeds available memory",
            ))?;
        for frame in frames {
            let col = i64::try_from(frame.x / u64::from(frame_columns)).map_err(|_| {
                Error::Unsupported {
                    reason: "JPEG Baseline Metal tile column exceeds i64".into(),
                }
            })?;
            requests.push(location.tile_request(col, row_i64));
        }
        // Choose the CPU before dispatch for sources the device cannot
        // decode. `RequireDevice` has no CPU route: its read below refuses.
        if metal_input.preference != EncodeBackendPreference::RequireDevice
            && !device_decodes_source_tiles(slide, &requests)
        {
            return Ok(JpegBaselineMetalEncodedRun::empty(
                frames.len(),
                Duration::ZERO,
            ));
        }
        let input_decode_started = Instant::now();
        let pixels = metal_input
            .read_source_tiles(slide, &requests)
            .map_err(|err| Error::SlideRead {
                message: format!("JPEG Baseline Metal input decode failed: {err}"),
            })?;
        if pixels.len() != frames.len() {
            return Err(Error::SlideRead {
                message: format!(
                    "JPEG Baseline Metal input decode returned {} tile(s), expected {}",
                    pixels.len(),
                    frames.len()
                ),
            });
        }
        let input_decode_duration = input_decode_started.elapsed();

        let tiles = jpeg_baseline_metal_tile_entries(pixels, frames)?;
        let Some(first) = tiles.first() else {
            return Ok(JpegBaselineMetalEncodedRun::empty(
                frames.len(),
                input_decode_duration,
            ));
        };
        let bytes_per_pixel = u64::try_from(first.format.bytes_per_pixel()).map_err(|_| {
            Error::UnsupportedPixelData {
                reason: "JPEG Baseline Metal bytes-per-pixel exceeds u64".into(),
            }
        })?;
        let prepared_frame_bytes = u64::from(frame_columns)
            .checked_mul(u64::from(frame_rows))
            .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
            .ok_or_else(|| Error::UnsupportedPixelData {
                reason: "JPEG Baseline Metal prepared frame byte length overflow".into(),
            })?;
        if prepared_frame_bytes > max_prepared_frame_bytes {
            return Err(Error::UnsupportedPixelData {
                reason: format!(
                    "prepared tile buffer requires {prepared_frame_bytes} bytes, exceeding configured limit {max_prepared_frame_bytes}"
                ),
            });
        }

        let encode_started = Instant::now();
        let encoded = encode_jpeg_baseline_metal_device_tile_batch(
            &tiles,
            frame_columns,
            frame_rows,
            jpeg_quality,
            metal_input.jpeg_encode_session()?,
        )?;
        if encoded.len() != tiles.len() {
            return Err(Error::Encode {
                message: format!(
                    "JPEG Baseline Metal encode returned {} frame(s), expected {}",
                    encoded.len(),
                    tiles.len()
                ),
            });
        }
        let encode_duration = encode_started.elapsed();
        Ok(JpegBaselineMetalEncodedRun {
            frames: encoded.into_iter().map(Some).collect(),
            input_decode_duration,
            encode_duration,
            input_decode_batches: 1,
            encode_batches: 1,
        })
    })
}

/// Returns `pixels` once each tile has the geometry of its frame.
pub(super) fn jpeg_baseline_metal_tile_entries(
    pixels: Vec<wsi_rs::output::metal::MetalDeviceTile>,
    frames: &[JpegBaselineFallbackFrame],
) -> Result<Vec<wsi_rs::output::metal::MetalDeviceTile>, Error> {
    for (tile, frame) in pixels.iter().zip(frames) {
        if tile.width != frame.width || tile.height != frame.height {
            return Err(Error::Unsupported {
                reason: format!(
                    "JPEG Baseline Metal input geometry changed: expected {}x{}, got {}x{}",
                    frame.width, frame.height, tile.width, tile.height
                ),
            });
        }
    }
    Ok(pixels)
}
