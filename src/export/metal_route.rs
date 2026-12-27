use wsi_rs::TileLayout;

use super::metal_row_batch::WholeLevelStripLayout;

/// How device-decoded source tiles supply an output tile grid.
#[derive(Debug, Clone, Copy)]
pub(super) enum MetalTileSource {
    /// Every output tile is one source tile.
    Aligned,
    /// Output tiles are composed from source tiles of this layout.
    Composed(WholeLevelStripLayout),
}

/// The level's source tile size: its tiles, or the virtual tiles of a
/// whole-level image.
pub(super) fn source_tile_size(level: &wsi_rs::Level) -> Option<(u32, u32)> {
    match level.tile_layout {
        TileLayout::Regular {
            tile_width,
            tile_height,
            ..
        }
        | TileLayout::WholeLevel {
            virtual_tile_width: tile_width,
            virtual_tile_height: tile_height,
            ..
        } => Some((tile_width, tile_height)),
        _ => None,
    }
}

pub(super) fn metal_tile_source(level: &wsi_rs::Level, tile_size: u32) -> Option<MetalTileSource> {
    let (width, height) = source_tile_size(level)?;
    if (width, height) == (tile_size, tile_size) {
        return Some(MetalTileSource::Aligned);
    }
    (width != 0 && height != 0).then_some(MetalTileSource::Composed(WholeLevelStripLayout {
        width,
        height,
    }))
}

pub(super) fn output_frame_maps_to_wsi_rs_tile(
    level: &wsi_rs::Level,
    frame_columns: u32,
    frame_rows: u32,
) -> bool {
    source_tile_size(level) == Some((frame_columns, frame_rows))
}
