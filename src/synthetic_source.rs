use std::path::Path;

use dicom_core::{DataElement, PrimitiveValue, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;

use crate::error::allocation_error;
use crate::tile::checked_sample_count;
use crate::Error;

pub(crate) fn deterministic_rgb_pixels(width: u32, height: u32) -> Result<Vec<u8>, Error> {
    let byte_len = checked_sample_count(width, height, 3).ok_or_else(|| Error::Unsupported {
        reason: "synthetic RGB source dimensions overflow platform limits".into(),
    })?;
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(byte_len)
        .map_err(allocation_error(
            "synthetic RGB source exceeds available memory",
        ))?;
    for y in 0..height {
        for x in 0..width {
            pixels.push((x.wrapping_mul(37).wrapping_add(y.wrapping_mul(11))) as u8);
            pixels.push((x.wrapping_mul(17).wrapping_add(y.wrapping_mul(29))) as u8);
            pixels.push((x.wrapping_mul(7).wrapping_add(y.wrapping_mul(43))) as u8);
        }
    }
    Ok(pixels)
}

pub(crate) fn write_rgb_source_dicom(
    path: &Path,
    sop_instance_uid: &str,
    series_instance_uid: &str,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
) -> Result<(), Error> {
    let rows = u16::try_from(height).map_err(|_| Error::Unsupported {
        reason: "RGB source height exceeds DICOM Rows range".into(),
    })?;
    let columns = u16::try_from(width).map_err(|_| Error::Unsupported {
        reason: "RGB source width exceeds DICOM Columns range".into(),
    })?;
    let expected_len =
        checked_sample_count(width, height, 3).ok_or_else(|| Error::Unsupported {
            reason: "RGB source dimensions overflow platform limits".into(),
        })?;
    if pixels.len() != expected_len {
        return Err(Error::DicomWrite {
            path: path.to_path_buf(),
            message: format!(
                "RGB source pixel buffer has {} byte(s), expected {expected_len}",
                pixels.len()
            ),
        });
    }

    let elements = [
        (
            tags::SOP_CLASS_UID,
            VR::UI,
            PrimitiveValue::from(uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE),
        ),
        (tags::SOP_INSTANCE_UID, VR::UI, sop_instance_uid.into()),
        (
            tags::SERIES_INSTANCE_UID,
            VR::UI,
            series_instance_uid.into(),
        ),
        (
            tags::IMAGE_TYPE,
            VR::CS,
            "ORIGINAL\\PRIMARY\\VOLUME\\NONE".into(),
        ),
        (tags::ROWS, VR::US, rows.into()),
        (tags::COLUMNS, VR::US, columns.into()),
        (tags::TOTAL_PIXEL_MATRIX_ROWS, VR::UL, height.into()),
        (tags::TOTAL_PIXEL_MATRIX_COLUMNS, VR::UL, width.into()),
        (tags::PIXEL_SPACING, VR::DS, "0.0005\\0.0005".into()),
        (tags::NUMBER_OF_FRAMES, VR::IS, 1u32.into()),
        (tags::SAMPLES_PER_PIXEL, VR::US, 3u16.into()),
        (tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "RGB".into()),
        (tags::PLANAR_CONFIGURATION, VR::US, 0u16.into()),
        (tags::BITS_ALLOCATED, VR::US, 8u16.into()),
        (tags::BITS_STORED, VR::US, 8u16.into()),
        (tags::HIGH_BIT, VR::US, 7u16.into()),
        (tags::PIXEL_REPRESENTATION, VR::US, 0u16.into()),
        (tags::PIXEL_DATA, VR::OB, pixels.into()),
    ];
    let mut object = InMemDicomObject::new_empty();
    for (tag, vr, value) in elements {
        object.put(DataElement::new(tag, vr, value));
    }
    object
        .with_meta(crate::instance_context::vl_wsi_file_meta(
            sop_instance_uid,
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
        ))
        .map_err(|source| Error::DicomWrite {
            path: path.to_path_buf(),
            message: source.to_string(),
        })?
        .write_to_file(path)
        .map_err(|source| Error::DicomWrite {
            path: path.to_path_buf(),
            message: source.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_rgb_geometry_overflow_fails_before_allocation_or_write() {
        assert!(deterministic_rgb_pixels(u32::MAX, u32::MAX).is_err());

        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("oversized.dcm");
        let error = write_rgb_source_dicom(
            &path,
            "1.2.826.0.1.3680043.10.999.1",
            "1.2.826.0.1.3680043.10.999.2",
            u32::from(u16::MAX) + 1,
            1,
            Vec::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Columns"));
        assert!(!path.exists());
    }
}
