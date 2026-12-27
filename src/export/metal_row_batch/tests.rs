use j2k::J2kLosslessSamples;
use wsi_rs::{RegionRequest, Slide};

use super::super::metal_input::{
    try_encode_metal_input_tile_run, MetalEncodedTileRun, MetalInputTileReader,
    MetalInputTileRunRequest,
};
use super::{metal_row_batch_rows, try_encode_metal_input_tile_grid_pipeline_run};
use crate::coordinate::InstanceCoordinate;
use crate::encode::{encode_dicom_j2k_lossless, DicomJ2kEncoder};
use crate::options::{CodecValidation, EncodeBackendPreference, TransferSyntax};
use crate::test_support::{decode_j2k_frame_for_test, write_tiled_jp2k_rgb_tiff};
use crate::tile::prepare_tile_samples;

#[test]
fn metal_row_batch_rows_prefers_explicit_rows_then_target_tiles_and_caps_remaining_rows() {
    assert_eq!(
        metal_row_batch_rows(0, 10, 5, Some(3), Some(96)).unwrap(),
        3
    );
    assert_eq!(metal_row_batch_rows(0, 10, 20, None, Some(64)).unwrap(), 4);
    assert_eq!(metal_row_batch_rows(8, 10, 20, None, Some(96)).unwrap(), 2);
}

const SOURCE_TILE: u32 = 16;
/// Three source tile columns and five rows, both ending in a half tile.
const WIDTH: u32 = 40;
const HEIGHT: u32 = 72;

/// A reversible JPEG 2000 RGB source whose tiles decode on the device.
struct Source {
    _dir: tempfile::TempDir,
    slide: Slide,
}

impl Source {
    fn open() -> Option<Self> {
        if j2k_metal_support::system_default_device().is_err() {
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reversible.svs");
        let tiles: Vec<_> = (0..HEIGHT.div_ceil(SOURCE_TILE))
            .flat_map(|row| (0..WIDTH.div_ceil(SOURCE_TILE)).map(move |col| (col, row)))
            .map(|(col, row)| {
                let pixels: Vec<u8> = (0..SOURCE_TILE)
                    .flat_map(|y| (0..SOURCE_TILE).map(move |x| (x, y)))
                    .flat_map(|(x, y)| {
                        let (x, y) = (col * SOURCE_TILE + x, row * SOURCE_TILE + y);
                        [
                            (x * 7 + y * 3) as u8,
                            (x * 5) as u8 ^ (y * 11) as u8,
                            (x + y * 13) as u8,
                        ]
                    })
                    .collect();
                let samples =
                    J2kLosslessSamples::new(&pixels, SOURCE_TILE, SOURCE_TILE, 3, 8, false)
                        .unwrap();
                encode_dicom_j2k_lossless(samples, EncodeBackendPreference::CpuOnly).unwrap()
            })
            .collect();
        write_tiled_jp2k_rgb_tiff(&path, WIDTH, HEIGHT, SOURCE_TILE, SOURCE_TILE, &tiles);
        Some(Self {
            slide: Slide::open(&path).unwrap(),
            _dir: dir,
        })
    }

    fn reader(&self, pipeline_depth: usize, row_batch_rows: Option<usize>) -> MetalInputTileReader {
        MetalInputTileReader::new(EncodeBackendPreference::RequireDevice, true)
            .with_row_batch_tuning(row_batch_rows, Some(96))
            .with_pipeline_depth(pipeline_depth)
    }

    fn request(
        &self,
        tile_size: u32,
        row: u64,
        start_col: u64,
        tile_count: usize,
    ) -> MetalInputTileRunRequest<'_> {
        MetalInputTileRunRequest {
            level: &self.slide.dataset().scenes[0].series[0].levels[0],
            location: InstanceCoordinate::first_series_level(0),
            row,
            start_col,
            tile_count,
            matrix_columns: u64::from(WIDTH),
            matrix_rows: u64::from(HEIGHT),
            tile_size,
        }
    }

    fn encode_run(
        &self,
        reader: &mut MetalInputTileReader,
        encoder: &mut DicomJ2kEncoder,
        tile_size: u32,
        row: u64,
        start_col: u64,
        tile_count: usize,
    ) -> MetalEncodedTileRun {
        try_encode_metal_input_tile_run(
            &self.slide,
            reader,
            encoder,
            self.request(tile_size, row, start_col, tile_count),
        )
        .unwrap()
    }

    /// Asserts each encoded tile of `run` decodes to the CPU-prepared frame.
    fn assert_run_pixels(
        &self,
        run: MetalEncodedTileRun,
        tile_size: u32,
        row: u64,
        start_col: u64,
    ) {
        assert!(run.used_gpu_input);
        for (offset, tile) in run.tiles.into_iter().enumerate() {
            let (frame, profile) = tile.expect("device encoded tile");
            assert!(frame.used_device_encode);
            let x = (start_col + offset as u64) * u64::from(tile_size);
            let y = row * u64::from(tile_size);
            let size = (
                (u64::from(WIDTH) - x).min(u64::from(tile_size)) as u32,
                (u64::from(HEIGHT) - y).min(u64::from(tile_size)) as u32,
            );
            let region = self
                .slide
                .read_region(&RegionRequest::new(
                    0usize,
                    0usize,
                    0u32,
                    (x as i64, y as i64),
                    size,
                ))
                .unwrap();
            let expected = prepare_tile_samples(&region, tile_size, tile_size).unwrap();
            assert_eq!(
                decode_j2k_frame_for_test(
                    frame.codestream_bytes().unwrap().as_ref(),
                    tile_size,
                    tile_size,
                    profile.components,
                    profile.bits_allocated,
                ),
                expected.bytes.as_slice(),
                "tile at column {} of row {row}",
                start_col + offset as u64
            );
        }
    }
}

fn device_encoder() -> DicomJ2kEncoder {
    DicomJ2kEncoder::new(
        EncodeBackendPreference::RequireDevice,
        TransferSyntax::Htj2kLosslessRpcl,
        CodecValidation::RoundTrip,
    )
}

/// The batch counters a run reports to the export metrics.
fn run_counters(run: &MetalEncodedTileRun) -> (usize, u64, u64, u64, usize, Option<usize>) {
    (
        run.tiles.len(),
        run.input_decode_batches,
        run.compose_batches,
        run.encode_batches,
        run.row_batch_rows,
        run.row_batch_target_tiles,
    )
}

#[test]
fn aligned_partial_row_is_one_decode_batch_without_composition() {
    let Some(source) = Source::open() else {
        return;
    };
    let mut reader = source.reader(2, Some(2));
    let mut encoder = device_encoder();

    // Columns 1..3 of 3: an interior tile and the half-width edge tile.
    let run = source.encode_run(&mut reader, &mut encoder, SOURCE_TILE, 1, 1, 2);

    assert_eq!(run_counters(&run), (2, 1, 0, 2, 1, Some(96)));
    source.assert_run_pixels(run, SOURCE_TILE, 1, 1);
}

#[test]
fn composed_partial_row_packs_source_tiles_once() {
    let Some(source) = Source::open() else {
        return;
    };
    let mut reader = source.reader(2, Some(2));
    let mut encoder = device_encoder();

    // Column 1 of 2 at twice the source tile size: the edge column.
    let run = source.encode_run(&mut reader, &mut encoder, 2 * SOURCE_TILE, 1, 1, 1);

    assert_eq!(run_counters(&run), (1, 1, 1, 1, 1, Some(96)));
    source.assert_run_pixels(run, 2 * SOURCE_TILE, 1, 1);
}

/// Encodes every full row of the source in order, as the row dispatcher does
/// once the source policy admits lookahead, and returns each run's counters
/// after checking its pixels.
fn encode_level(
    source: &Source,
    tile_size: u32,
    pipeline_depth: usize,
) -> Vec<(usize, u64, u64, u64, usize, Option<usize>)> {
    let mut reader = source.reader(pipeline_depth, Some(2));
    let mut encoder = device_encoder();
    let tiles_across = WIDTH.div_ceil(tile_size) as usize;
    (0..u64::from(HEIGHT.div_ceil(tile_size)))
        .map(|row| {
            let request = source.request(tile_size, row, 0, tiles_across);
            let cached = reader.encoded_row_runs.remove(&request.row_run_key());
            let run = cached
                .or_else(|| {
                    try_encode_metal_input_tile_grid_pipeline_run(
                        &source.slide,
                        &mut reader,
                        &mut encoder,
                        request,
                    )
                    .unwrap()
                })
                .unwrap_or_else(|| {
                    try_encode_metal_input_tile_run(
                        &source.slide,
                        &mut reader,
                        &mut encoder,
                        request,
                    )
                    .unwrap()
                });
            let counters = run_counters(&run);
            source.assert_run_pixels(run, tile_size, row, 0);
            counters
        })
        .collect()
}

#[test]
fn aligned_level_encodes_two_row_grids_and_serves_the_second_row_from_cache() {
    let Some(source) = Source::open() else {
        return;
    };
    // Rows 0-1 and 2-3 are grids; the last row is a lone, half-height row.
    let expected = vec![
        (3, 1, 0, 2, 2, Some(96)),
        (3, 0, 0, 0, 0, None),
        (3, 1, 0, 2, 2, Some(96)),
        (3, 0, 0, 0, 0, None),
        (3, 1, 0, 1, 1, Some(96)),
    ];

    assert_eq!(encode_level(&source, SOURCE_TILE, 1), expected);
    assert_eq!(encode_level(&source, SOURCE_TILE, 2), expected);
}

#[test]
fn composed_level_encodes_two_row_grids_and_serves_the_second_row_from_cache() {
    let Some(source) = Source::open() else {
        return;
    };
    // Rows 0-1 are one grid; the last row is a lone, quarter-height row.
    let expected = vec![
        (2, 1, 1, 1, 2, Some(96)),
        (2, 0, 0, 0, 0, None),
        (2, 1, 1, 1, 1, Some(96)),
    ];

    assert_eq!(encode_level(&source, 2 * SOURCE_TILE, 1), expected);
    assert_eq!(encode_level(&source, 2 * SOURCE_TILE, 2), expected);
}
