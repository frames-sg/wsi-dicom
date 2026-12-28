//! The Explicit VR Little Endian framing (PS3.5 7.1.2 and 7.5) of the
//! elements the writer streams itself instead of building in memory.
//!
//! Each field is written with its own `write_all`, in the order it is
//! encoded: the byte budgets of the callers count what was written when a
//! limit is reached, so the write boundaries are part of their messages.

use std::io::{self, Write};

use wsi_dicom_core::Tag;

pub(super) use wsi_dicom_annotations::format_dicom_decimal as format_ds;

const ITEM: Tag = Tag(0xFFFE, 0xE000);
const ITEM_DELIMITATION: Tag = Tag(0xFFFE, 0xE00D);
const SEQUENCE_DELIMITATION: Tag = Tag(0xFFFE, 0xE0DD);

fn write_tag(output: &mut impl Write, tag: Tag) -> io::Result<()> {
    output.write_all(&tag.group().to_le_bytes())?;
    output.write_all(&tag.element().to_le_bytes())
}

/// The header of an element whose VR has a 32-bit Value Length (OB, OV, SQ):
/// tag, VR, two reserved bytes, length.
pub(super) fn write_long_element_header(
    output: &mut impl Write,
    tag: Tag,
    vr: &[u8; 2],
    length: u32,
) -> io::Result<()> {
    write_tag(output, tag)?;
    output.write_all(vr)?;
    output.write_all(&[0, 0])?;
    output.write_all(&length.to_le_bytes())
}

/// The header of an element whose VR has a 16-bit Value Length: tag, VR,
/// length.
pub(super) fn write_short_element_header(
    output: &mut impl Write,
    tag: Tag,
    vr: &[u8; 2],
    length: u16,
) -> io::Result<()> {
    write_tag(output, tag)?;
    output.write_all(vr)?;
    output.write_all(&length.to_le_bytes())
}

/// An Item tag and its length; `u32::MAX` leaves the length undefined.
pub(super) fn write_item_header(output: &mut impl Write, length: u32) -> io::Result<()> {
    write_tag(output, ITEM)?;
    output.write_all(&length.to_le_bytes())
}

/// Ends an Item of undefined length.
pub(super) fn write_item_delimiter(output: &mut impl Write) -> io::Result<()> {
    write_tag(output, ITEM_DELIMITATION)?;
    output.write_all(&0u32.to_le_bytes())
}

/// Ends a Sequence of undefined length, or the Fragments of encapsulated
/// Pixel Data.
pub(super) fn write_sequence_delimiter(output: &mut impl Write) -> io::Result<()> {
    write_tag(output, SEQUENCE_DELIMITATION)?;
    output.write_all(&0u32.to_le_bytes())
}
