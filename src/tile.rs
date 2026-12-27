#[cfg(all(feature = "metal", target_os = "macos"))]
use wsi_rs::PixelFormat as WsiPixelFormat;
use wsi_rs::{ColorSpace, CpuTile, CpuTileData, CpuTileLayout, SampleType};

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PixelProfile {
    pub(crate) components: u8,
    pub(crate) bits_allocated: u16,
    pub(crate) photometric_interpretation: &'static str,
}

impl PixelProfile {
    pub(crate) const fn monochrome2(bits_allocated: u16) -> Self {
        Self {
            components: 1,
            bits_allocated,
            photometric_interpretation: "MONOCHROME2",
        }
    }

    pub(crate) const fn rgb(bits_allocated: u16) -> Self {
        Self {
            components: 3,
            bits_allocated,
            photometric_interpretation: "RGB",
        }
    }
}

#[derive(Debug)]
pub(crate) struct PreparedTile {
    pub(crate) bytes: std::sync::Arc<Vec<u8>>,
    pub(crate) profile: PixelProfile,
}

#[cfg(any(test, feature = "bench-internals"))]
pub(crate) fn prepare_tile_samples(
    tile: &CpuTile,
    output_width: u32,
    output_height: u32,
) -> Result<PreparedTile, Error> {
    prepare_tile_samples_with_limit(tile, output_width, output_height, usize::MAX)
}

pub(crate) fn prepare_tile_samples_with_limit(
    tile: &CpuTile,
    output_width: u32,
    output_height: u32,
    max_prepared_bytes: usize,
) -> Result<PreparedTile, Error> {
    if tile.layout() != CpuTileLayout::Interleaved {
        return Err(Error::UnsupportedPixelData {
            reason: "only interleaved CPU tiles are supported".into(),
        });
    }
    let profile = pixel_profile(tile)?;
    if tile.width() > output_width || tile.height() > output_height {
        return Err(Error::UnsupportedPixelData {
            reason: format!(
                "source tile {}x{} exceeds requested output tile {}x{}",
                tile.width(),
                tile.height(),
                output_width,
                output_height
            ),
        });
    }
    if let Some(bytes) = exact_size_u8_tile_bytes(tile, output_width, output_height, profile) {
        check_prepared_len(bytes.len(), max_prepared_bytes)?;
        return Ok(PreparedTile {
            bytes: tile
                .pixels_arc()
                .expect("validated exact U8 tile has shared U8 storage"),
            profile,
        });
    }
    let sample_size = usize::from(profile.bits_allocated / 8);
    let out_len = prepared_tile_len(output_width, output_height, profile.components, sample_size)?;
    check_prepared_len(out_len, max_prepared_bytes)?;
    let mut out = vec![0u8; out_len];
    match tile.data() {
        CpuTileData::U8(bytes) => {
            copy_u8_tile(tile, bytes.as_slice(), profile, output_width, &mut out)?
        }
        CpuTileData::U16(samples) => {
            copy_u16_tile(tile, samples.as_slice(), profile, output_width, &mut out)?;
        }
        CpuTileData::F32(_) => {
            return Err(Error::UnsupportedPixelData {
                reason: "Float32 requires an explicit windowing/conversion policy".into(),
            });
        }
        _ => {
            return Err(Error::UnsupportedPixelData {
                reason: "unsupported CPU tile sample storage".into(),
            });
        }
    }
    Ok(PreparedTile {
        bytes: std::sync::Arc::new(out),
        profile,
    })
}

fn check_prepared_len(len: usize, max_prepared_bytes: usize) -> Result<(), Error> {
    if len > max_prepared_bytes {
        return Err(Error::UnsupportedPixelData {
            reason: format!(
                "prepared tile buffer requires {len} bytes, exceeding configured limit {max_prepared_bytes}"
            ),
        });
    }
    Ok(())
}

/// Samples in `width * height` pixels of `samples_per_pixel` samples, or
/// `None` when the count overflows `usize`.
pub(crate) fn checked_sample_count(
    width: u32,
    height: u32,
    samples_per_pixel: usize,
) -> Option<usize> {
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(samples_per_pixel)
}

fn prepared_tile_len(
    width: u32,
    height: u32,
    components: u8,
    sample_size: usize,
) -> Result<usize, Error> {
    let width = usize::try_from(width).map_err(|_| Error::UnsupportedPixelData {
        reason: "tile width exceeds platform addressable memory".into(),
    })?;
    let height = usize::try_from(height).map_err(|_| Error::UnsupportedPixelData {
        reason: "tile height exceeds platform addressable memory".into(),
    })?;
    width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(usize::from(components)))
        .and_then(|samples| samples.checked_mul(sample_size))
        .ok_or_else(|| Error::UnsupportedPixelData {
            reason: "prepared tile buffer length overflow".into(),
        })
}

#[cfg(all(feature = "metal", target_os = "macos"))]
pub(crate) fn pixel_profile_from_device_format(
    format: j2k::PixelFormat,
) -> Result<PixelProfile, Error> {
    match format {
        j2k::PixelFormat::Gray8 => Ok(PixelProfile::monochrome2(8)),
        j2k::PixelFormat::Rgb8 => Ok(PixelProfile::rgb(8)),
        j2k::PixelFormat::Gray16 => Ok(PixelProfile::monochrome2(16)),
        j2k::PixelFormat::Rgb16 => Ok(PixelProfile::rgb(16)),
        j2k::PixelFormat::Rgba8 | j2k::PixelFormat::Rgba16 => Err(Error::UnsupportedPixelData {
            reason: "Metal RGBA tiles require an explicit alpha composite policy".into(),
        }),
        _ => Err(Error::UnsupportedPixelData {
            reason: "unsupported Metal tile pixel format".into(),
        }),
    }
}

#[cfg(all(feature = "metal", target_os = "macos"))]
pub(crate) fn pixel_profile_from_wsi_device_format(
    format: WsiPixelFormat,
) -> Result<PixelProfile, Error> {
    pixel_profile_from_device_format(j2k::PixelFormat::from(format))
}

fn pixel_profile(tile: &CpuTile) -> Result<PixelProfile, Error> {
    let bits_allocated = match tile.data().sample_type() {
        SampleType::Uint8 => 8,
        SampleType::Uint16 => 16,
        SampleType::Float32 => {
            return Err(Error::UnsupportedPixelData {
                reason: "Float32 requires an explicit windowing/conversion policy".into(),
            });
        }
        _ => {
            return Err(Error::UnsupportedPixelData {
                reason: "unsupported CPU tile sample type".into(),
            });
        }
    };
    match (tile.color_space(), tile.channels()) {
        (_, 1) => Ok(PixelProfile::monochrome2(bits_allocated)),
        // RGBA is written as RGB once its alpha is checked to be opaque.
        (_, 3) | (ColorSpace::Rgba, 4) => Ok(PixelProfile::rgb(bits_allocated)),
        _ => Err(Error::UnsupportedPixelData {
            reason: format!(
                "unsupported color space {:?} with {} channels",
                tile.color_space(),
                tile.channels()
            ),
        }),
    }
}

fn exact_size_u8_tile_bytes(
    tile: &CpuTile,
    output_width: u32,
    output_height: u32,
    profile: PixelProfile,
) -> Option<&[u8]> {
    if tile.width() != output_width
        || tile.height() != output_height
        || profile.bits_allocated != 8
        || tile.channels() != u16::from(profile.components)
        || !matches!(profile.components, 1 | 3)
    {
        return None;
    }
    let CpuTileData::U8(bytes) = tile.data() else {
        return None;
    };
    let expected_len =
        checked_sample_count(tile.width(), tile.height(), usize::from(tile.channels()))?;
    (bytes.len() == expected_len).then_some(bytes.as_slice())
}

struct TileCopyGeometry {
    src_components: usize,
    dst_components: usize,
    tile_width: usize,
    tile_height: usize,
    output_width: usize,
    expected_src: usize,
}

fn tile_copy_geometry(
    tile: &CpuTile,
    profile: PixelProfile,
    output_width: u32,
) -> Result<TileCopyGeometry, Error> {
    let src_components = usize::from(tile.channels());
    let dst_components = usize::from(profile.components);
    let tile_width = usize::try_from(tile.width()).map_err(|_| Error::UnsupportedPixelData {
        reason: "tile width exceeds platform addressable memory".into(),
    })?;
    let tile_height = usize::try_from(tile.height()).map_err(|_| Error::UnsupportedPixelData {
        reason: "tile height exceeds platform addressable memory".into(),
    })?;
    let output_width = usize::try_from(output_width).map_err(|_| Error::UnsupportedPixelData {
        reason: "output tile width exceeds platform addressable memory".into(),
    })?;
    let expected_src = tile_width
        .checked_mul(tile_height)
        .and_then(|pixels| pixels.checked_mul(src_components))
        .ok_or_else(|| Error::UnsupportedPixelData {
            reason: "source tile buffer length overflow".into(),
        })?;

    Ok(TileCopyGeometry {
        src_components,
        dst_components,
        tile_width,
        tile_height,
        output_width,
        expected_src,
    })
}

fn copy_u8_tile(
    tile: &CpuTile,
    bytes: &[u8],
    profile: PixelProfile,
    output_width: u32,
    out: &mut [u8],
) -> Result<(), Error> {
    let geometry = tile_copy_geometry(tile, profile, output_width)?;
    if bytes.len() < geometry.expected_src {
        return Err(Error::UnsupportedPixelData {
            reason: format!(
                "source tile buffer is shorter than expected: {} < {expected_src}",
                bytes.len(),
                expected_src = geometry.expected_src
            ),
        });
    }
    if geometry.tile_width == 0 || geometry.tile_height == 0 {
        return Ok(());
    }
    if geometry.src_components == geometry.dst_components {
        let row_bytes = geometry.tile_width * geometry.dst_components;
        let stride = geometry.output_width * geometry.dst_components;
        for (source, destination) in bytes[..geometry.expected_src]
            .chunks_exact(row_bytes)
            .zip(out.chunks_exact_mut(stride))
        {
            destination[..row_bytes].copy_from_slice(source);
        }
        return Ok(());
    }
    // The only supported channel conversion is RGBA to RGB. Sparse holes
    // are transparent black; every other pixel must be opaque.
    for (row, output_row) in bytes[..geometry.expected_src]
        .chunks_exact(geometry.tile_width * 4)
        .zip(out.chunks_exact_mut(geometry.output_width * 3))
    {
        for (&[r, g, b, a], dest) in row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(output_row.as_chunks_mut::<3>().0)
        {
            if a != u8::MAX && [r, g, b, a] != [0; 4] {
                return Err(Error::UnsupportedPixelData {
                    reason: "non-opaque alpha requires an explicit composite policy".into(),
                });
            }
            *dest = [r, g, b];
        }
    }
    Ok(())
}

fn copy_u16_tile(
    tile: &CpuTile,
    samples: &[u16],
    profile: PixelProfile,
    output_width: u32,
    out: &mut [u8],
) -> Result<(), Error> {
    let geometry = tile_copy_geometry(tile, profile, output_width)?;
    if samples.len() < geometry.expected_src {
        return Err(Error::UnsupportedPixelData {
            reason: format!(
                "source tile sample buffer is shorter than expected: {} < {expected_src}",
                samples.len(),
                expected_src = geometry.expected_src
            ),
        });
    }
    if geometry.tile_width == 0 || geometry.tile_height == 0 {
        return Ok(());
    }
    let source_stride = geometry.tile_width * geometry.src_components;
    let output_stride = geometry.output_width * geometry.dst_components * 2;
    for (row, output_row) in samples[..geometry.expected_src]
        .chunks_exact(source_stride)
        .zip(out.chunks_exact_mut(output_stride))
    {
        if geometry.src_components == geometry.dst_components {
            for (sample, dest) in row.iter().zip(output_row.as_chunks_mut::<2>().0) {
                *dest = sample.to_le_bytes();
            }
        } else {
            for (&[r, g, b, a], dest) in row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(output_row.as_chunks_mut::<6>().0)
            {
                if a != u16::MAX && [r, g, b, a] != [0; 4] {
                    return Err(Error::UnsupportedPixelData {
                        reason: "non-opaque alpha requires an explicit composite policy".into(),
                    });
                }
                let [rl, rh] = r.to_le_bytes();
                let [gl, gh] = g.to_le_bytes();
                let [bl, bh] = b.to_le_bytes();
                *dest = [rl, rh, gl, gh, bl, bh];
            }
        }
    }
    Ok(())
}

pub(crate) fn optical_path_groups(channels: u32) -> Vec<u32> {
    (0..channels).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_u8_preparation_retains_source_storage_without_copying() {
        let tile = cpu_tile(
            2,
            1,
            3,
            ColorSpace::Rgb,
            CpuTileLayout::Interleaved,
            CpuTileData::u8(vec![1, 2, 3, 4, 5, 6]),
        );
        let source = tile.as_u8().unwrap().as_ptr();
        let prepared = prepare_tile_samples(&tile, 2, 1).unwrap();
        assert_eq!(prepared.bytes.as_ptr(), source);
        drop(tile);
        assert_eq!(&prepared.bytes[..], &[1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn empty_source_pads_without_row_chunks() {
        for (width, height) in [(0, 1), (1, 0)] {
            for (data, expected) in [
                (CpuTileData::u8(Vec::new()), vec![0; 12]),
                (CpuTileData::u16(Vec::new()), vec![0; 24]),
            ] {
                let tile = cpu_tile(
                    width,
                    height,
                    3,
                    ColorSpace::Rgb,
                    CpuTileLayout::Interleaved,
                    data,
                );
                assert_eq!(
                    prepare_tile_samples(&tile, 2, 2).unwrap().bytes.as_slice(),
                    expected
                );
            }
        }
    }

    fn cpu_tile(
        width: u32,
        height: u32,
        channels: u16,
        color_space: ColorSpace,
        layout: CpuTileLayout,
        data: CpuTileData,
    ) -> CpuTile {
        CpuTile::new(width, height, channels, color_space, layout, data).unwrap()
    }

    #[test]
    fn pixel_profile_follows_the_channel_count_and_sample_type() {
        for (channels, data, expected) in [
            (1, CpuTileData::u8(vec![0]), (1, 8, "MONOCHROME2")),
            (1, CpuTileData::u16(vec![0]), (1, 16, "MONOCHROME2")),
            (3, CpuTileData::u8(vec![0; 3]), (3, 8, "RGB")),
            (3, CpuTileData::u16(vec![0; 3]), (3, 16, "RGB")),
            (4, CpuTileData::u8(vec![u8::MAX; 4]), (3, 8, "RGB")),
            (4, CpuTileData::u16(vec![u16::MAX; 4]), (3, 16, "RGB")),
        ] {
            let space = match channels {
                1 => ColorSpace::Grayscale,
                3 => ColorSpace::Rgb,
                _ => ColorSpace::Rgba,
            };
            let tile = cpu_tile(1, 1, channels, space, CpuTileLayout::Interleaved, data);
            let profile = prepare_tile_samples(&tile, 1, 1).unwrap().profile;
            let (components, bits_allocated, photometric_interpretation) = expected;
            assert_eq!(
                profile,
                PixelProfile {
                    components,
                    bits_allocated,
                    photometric_interpretation,
                }
            );
        }
    }

    #[test]
    fn prepare_tile_samples_copies_u8_rgb_and_pads_requested_output() {
        let tile = cpu_tile(
            2,
            1,
            3,
            ColorSpace::Rgb,
            CpuTileLayout::Interleaved,
            CpuTileData::u8(vec![1, 2, 3, 4, 5, 6]),
        );

        let prepared = prepare_tile_samples(&tile, 3, 2).unwrap();

        assert_eq!(prepared.profile.components, 3);
        assert_eq!(prepared.profile.bits_allocated, 8);
        assert_eq!(prepared.profile.photometric_interpretation, "RGB");
        assert_eq!(prepared.bytes.len(), 18);
        assert_eq!(&prepared.bytes[..6], &[1, 2, 3, 4, 5, 6]);
        assert!(prepared.bytes[6..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn exact_size_u8_tile_bytes_fast_path_accepts_only_direct_copy_layouts() {
        let rgb = cpu_tile(
            2,
            1,
            3,
            ColorSpace::Rgb,
            CpuTileLayout::Interleaved,
            CpuTileData::u8(vec![1, 2, 3, 4, 5, 6]),
        );
        let gray = cpu_tile(
            2,
            1,
            1,
            ColorSpace::Grayscale,
            CpuTileLayout::Interleaved,
            CpuTileData::u8(vec![7, 8]),
        );
        let rgba = cpu_tile(
            1,
            1,
            4,
            ColorSpace::Rgba,
            CpuTileLayout::Interleaved,
            CpuTileData::u8(vec![1, 2, 3, u8::MAX]),
        );

        assert_eq!(
            exact_size_u8_tile_bytes(
                &rgb,
                2,
                1,
                PixelProfile {
                    components: 3,
                    bits_allocated: 8,
                    photometric_interpretation: "RGB",
                }
            ),
            Some(&[1, 2, 3, 4, 5, 6][..])
        );
        assert_eq!(
            exact_size_u8_tile_bytes(
                &gray,
                2,
                1,
                PixelProfile {
                    components: 1,
                    bits_allocated: 8,
                    photometric_interpretation: "MONOCHROME2",
                }
            ),
            Some(&[7, 8][..])
        );
        assert_eq!(
            exact_size_u8_tile_bytes(
                &rgba,
                1,
                1,
                PixelProfile {
                    components: 3,
                    bits_allocated: 8,
                    photometric_interpretation: "RGB",
                }
            ),
            None
        );
    }

    #[test]
    fn prepare_tile_samples_pads_each_u16_rgb_row_in_little_endian() {
        let tile = cpu_tile(
            1,
            2,
            3,
            ColorSpace::Rgb,
            CpuTileLayout::Interleaved,
            CpuTileData::u16(vec![0x0102, 0x0304, 0x0506, 0x0708, 0x090a, 0x0b0c]),
        );
        let prepared = prepare_tile_samples(&tile, 2, 2).unwrap();
        assert_eq!(
            prepared.bytes.as_slice(),
            &[2, 1, 4, 3, 6, 5, 0, 0, 0, 0, 0, 0, 8, 7, 10, 9, 12, 11, 0, 0, 0, 0, 0, 0,]
        );
    }

    #[test]
    fn prepare_tile_samples_copies_u16_rgba_when_alpha_is_opaque() {
        let tile = cpu_tile(
            1,
            1,
            4,
            ColorSpace::Rgba,
            CpuTileLayout::Interleaved,
            CpuTileData::u16(vec![0x0102, 0x0304, 0x0506, u16::MAX]),
        );

        let prepared = prepare_tile_samples(&tile, 1, 1).unwrap();

        assert_eq!(prepared.profile.components, 3);
        assert_eq!(prepared.profile.bits_allocated, 16);
        assert_eq!(
            prepared.bytes.as_slice(),
            &[0x02, 0x01, 0x04, 0x03, 0x06, 0x05]
        );
    }

    #[test]
    fn prepare_tile_samples_preserves_sparse_holes_as_black_padding() {
        for (data, expected) in [
            (
                CpuTileData::u8(vec![0, 0, 0, 0, 7, 8, 9, 255]),
                vec![0, 0, 0, 7, 8, 9],
            ),
            (
                CpuTileData::u16(vec![0, 0, 0, 0, 7, 8, 9, 65535]),
                vec![0, 0, 0, 0, 0, 0, 7, 0, 8, 0, 9, 0],
            ),
        ] {
            let tile = cpu_tile(2, 1, 4, ColorSpace::Rgba, CpuTileLayout::Interleaved, data);
            assert_eq!(
                prepare_tile_samples(&tile, 2, 1).unwrap().bytes.as_slice(),
                expected
            );
        }
    }

    #[test]
    fn prepare_tile_samples_rejects_unsupported_tile_layouts_and_alpha() {
        let planar = cpu_tile(
            1,
            1,
            1,
            ColorSpace::Grayscale,
            CpuTileLayout::Planar,
            CpuTileData::u8(vec![7]),
        );
        let err = match prepare_tile_samples(&planar, 1, 1) {
            Ok(_) => panic!("planar tile should be rejected"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("interleaved"));

        let translucent = cpu_tile(
            1,
            1,
            4,
            ColorSpace::Rgba,
            CpuTileLayout::Interleaved,
            CpuTileData::u8(vec![1, 2, 3, 127]),
        );
        let err = match prepare_tile_samples(&translucent, 1, 1) {
            Ok(_) => panic!("translucent tile should be rejected"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("alpha"));

        let float_tile = cpu_tile(
            1,
            1,
            1,
            ColorSpace::Grayscale,
            CpuTileLayout::Interleaved,
            CpuTileData::f32(vec![0.5]),
        );
        let err = match prepare_tile_samples(&float_tile, 1, 1) {
            Ok(_) => panic!("float tile should be rejected"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("Float32"));
    }

    #[test]
    fn prepare_tile_samples_rejects_configured_output_size_limit() {
        let tile = cpu_tile(
            2,
            2,
            3,
            ColorSpace::Rgb,
            CpuTileLayout::Interleaved,
            CpuTileData::u8(vec![0; 12]),
        );

        let err = prepare_tile_samples_with_limit(&tile, 2, 2, 11)
            .expect_err("prepared tile should exceed configured byte limit");

        assert!(err.to_string().contains("exceeding configured limit"));
    }

    #[test]
    fn optical_path_groups_match_channel_count() {
        assert_eq!(optical_path_groups(0), Vec::<u32>::new());
        assert_eq!(optical_path_groups(1), vec![0]);
        assert_eq!(optical_path_groups(4), vec![0, 1, 2, 3]);
    }
}
