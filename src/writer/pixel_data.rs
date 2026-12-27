use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dicom_core::{header::Header, DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

use super::encoding::{
    format_ds, write_item_header, write_long_element_header, write_sequence_delimiter,
};
use super::frame_index::{FrameIndexRecord, FrameIndexSpool};
use super::functional_groups::{dimension_organization_type, PerFrameFunctionalGroupsPlan};
use super::persistence::{flush_and_sync_dicom_writer, PendingDicomOutput};
use super::spool_path::frame_index_spool_path;
use crate::error::io_error;
use crate::Error;

pub(super) const DICOM_FILE_WRITE_BUFFER_BYTES: usize = 4 * 1024 * 1024;

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpooledPixelDataFragment {
    pub(crate) spool_offset: u64,
    pub(crate) padded_len: u32,
}

#[cfg(any(test, feature = "bench-internals"))]
pub(crate) fn pixel_data_offsets_from_lengths(lengths: &[u64]) -> Result<Vec<u64>, Error> {
    let mut offsets = Vec::new();
    offsets
        .try_reserve_exact(lengths.len())
        .map_err(|_| Error::Unsupported {
            reason: "extended offset table exceeds available memory".into(),
        })?;
    let mut next_extended_offset = 0u64;
    for &raw_len in lengths {
        let padded_len = u64::from(padded_fragment_len(raw_len)?);
        offsets.push(next_extended_offset);
        next_extended_offset = following_fragment_offset(next_extended_offset, padded_len)?;
    }
    Ok(offsets)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamedPixelDataWriteReport {
    pub(crate) frame_count: usize,
    pub(crate) total_raw_bytes: u64,
    pub(crate) metadata_bytes: u64,
    pub(crate) streaming_write_duration: Duration,
    pub(crate) pixel_data_patch_duration: Duration,
}

pub(crate) struct StreamingPixelDataFrameWriter<'a> {
    path: PathBuf,
    output: &'a mut BufWriter<File>,
    frame_count: usize,
    frames_written: usize,
    frame_index: FrameIndexSpool,
    next_extended_offset: u64,
    streaming_write_duration: Duration,
    total_raw_bytes: u64,
}

struct ExactFrameLengthWriter<'a, W: Write + ?Sized> {
    inner: &'a mut W,
    expected: u64,
    written: u64,
}

impl<W: Write + ?Sized> ExactFrameLengthWriter<'_, W> {
    fn finish(self) -> io::Result<()> {
        if self.written != self.expected {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "streamed PixelData wrote {} bytes, below declared frame length {}",
                    self.written, self.expected
                ),
            ));
        }
        Ok(())
    }
}

impl<W: Write + ?Sized> Write for ExactFrameLengthWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let requested = u64::try_from(bytes.len()).map_err(io::Error::other)?;
        let next = self
            .written
            .checked_add(requested)
            .ok_or_else(|| io::Error::other("streamed PixelData frame length overflow"))?;
        if next > self.expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "streamed PixelData write exceeds declared frame length {}",
                    self.expected
                ),
            ));
        }
        let written = self.inner.write(bytes)?;
        self.written = self
            .written
            .checked_add(u64::try_from(written).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("streamed PixelData frame length overflow"))?;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl StreamingPixelDataFrameWriter<'_> {
    pub(crate) fn push_frame(&mut self, codestream: &[u8]) -> Result<(), Error> {
        let raw_len = u64::try_from(codestream.len()).map_err(|_| Error::Unsupported {
            reason: "encoded frame length exceeds u64".into(),
        })?;
        self.push_frame_impl(raw_len, |output| output.write_all(codestream))
    }

    pub(crate) fn push_frame_from_reader(
        &mut self,
        raw_len: u64,
        reader: &mut impl Read,
    ) -> Result<(), Error> {
        self.push_frame_impl(raw_len, |output| {
            let copied = io::copy(&mut reader.take(raw_len), output)?;
            if copied != raw_len {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "streamed PixelData frame reader ended before declared length",
                ));
            }
            Ok(())
        })
    }

    pub(crate) fn push_frame_with(
        &mut self,
        raw_len: u64,
        write_frame: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> Result<(), Error> {
        self.push_frame_impl(raw_len, |output| {
            let mut exact = ExactFrameLengthWriter {
                inner: output,
                expected: raw_len,
                written: 0,
            };
            write_frame(&mut exact)?;
            exact.finish()
        })
    }

    fn push_frame_impl(
        &mut self,
        raw_len: u64,
        write_frame: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
    ) -> Result<(), Error> {
        if self.frames_written >= self.frame_count {
            return Err(Error::DicomWrite {
                path: self.path.clone(),
                message: format!(
                    "streamed PixelData received more than {} frame(s)",
                    self.frame_count
                ),
            });
        }
        let padded_len = padded_fragment_len(raw_len)?;
        let started = Instant::now();
        write_fragment(self.output, raw_len, padded_len, write_frame)
            .map_err(io_error(&self.path))?;
        self.streaming_write_duration = self
            .streaming_write_duration
            .saturating_add(started.elapsed());
        self.frame_index
            .push(0, self.next_extended_offset, raw_len)?;
        self.total_raw_bytes =
            self.total_raw_bytes
                .checked_add(raw_len)
                .ok_or_else(|| Error::Unsupported {
                    reason: "total streamed PixelData length overflow".into(),
                })?;
        self.next_extended_offset =
            following_fragment_offset(self.next_extended_offset, u64::from(padded_len))?;
        self.frames_written += 1;
        Ok(())
    }

    fn finish(self) -> Result<(StreamedPixelDataWriteReport, FrameIndexSpool), Error> {
        if self.frames_written != self.frame_count {
            return Err(Error::DicomWrite {
                path: self.path,
                message: format!(
                    "streamed PixelData wrote {} frame(s), expected {}",
                    self.frames_written, self.frame_count
                ),
            });
        }
        if self.frame_index.len() != self.frames_written as u64 {
            return Err(Error::DicomWrite {
                path: self.path,
                message: "streamed PixelData frame index count mismatch".into(),
            });
        }
        Ok((
            StreamedPixelDataWriteReport {
                frame_count: self.frames_written,
                total_raw_bytes: self.total_raw_bytes,
                metadata_bytes: 0,
                streaming_write_duration: self.streaming_write_duration,
                pixel_data_patch_duration: Duration::ZERO,
            },
            self.frame_index,
        ))
    }
}

pub(crate) struct StreamedDicomWritePlan {
    pub(crate) object: InMemDicomObject,
    pub(crate) meta: FileMetaTableBuilder,
    pub(crate) overwrite: bool,
    pub(crate) per_frame_plan: PerFrameFunctionalGroupsPlan,
    pub(crate) max_instance_metadata_bytes: u64,
    pub(crate) frame_count: usize,
    pub(crate) deferred_lossy_compression: Option<DeferredLossyCompression>,
}

pub(crate) struct DeferredLossyCompression {
    pub(crate) method: &'static str,
    pub(crate) uncompressed_bytes: u64,
}

const DEFERRED_LOSSY_RATIO_PLACEHOLDER: &str = "1.00000000000000";

pub(crate) fn write_dicom_object_with_streamed_pixel_data(
    path: &Path,
    plan: StreamedDicomWritePlan,
    write_frames: impl FnOnce(&mut StreamingPixelDataFrameWriter<'_>) -> Result<(), Error>,
) -> Result<StreamedPixelDataWriteReport, Error> {
    let StreamedDicomWritePlan {
        mut object,
        meta,
        overwrite,
        per_frame_plan,
        max_instance_metadata_bytes,
        frame_count,
        deferred_lossy_compression,
    } = plan;
    let organization = object
        .element(tags::DIMENSION_ORGANIZATION_TYPE)
        .ok()
        .and_then(|element| element.to_str().ok().map(|value| value.trim().to_string()));
    let expected = dimension_organization_type(per_frame_plan.is_sparse());
    if organization.as_deref() != Some(expected) {
        return Err(Error::DicomWrite {
            path: path.to_path_buf(),
            message: format!(
                "Dimension Organization Type {organization:?} does not match the {expected} frame plan"
            ),
        });
    }
    if usize::try_from(per_frame_plan.frame_count()).ok() != Some(frame_count) {
        return Err(Error::DicomWrite {
            path: path.to_path_buf(),
            message: "per-frame metadata plan does not match PixelData frame count".into(),
        });
    }
    let use_basic_offset_table = frame_count == 1;
    let offset_table_bytes = extended_offset_table_encoded_bytes(frame_count)?;
    let per_frame_budget = max_instance_metadata_bytes
        .checked_sub(offset_table_bytes)
        .ok_or_else(|| Error::InvalidOptions {
            reason: "max_instance_metadata_bytes is smaller than the extended offset tables".into(),
        })?;
    let per_frame_estimate = match per_frame_plan.encoded_len_with_limit(per_frame_budget) {
        Ok(bytes) => bytes,
        Err(Error::InvalidOptions { reason }) => {
            return Err(Error::InvalidOptions {
                reason: format!(
                    "instance metadata exceeds max_instance_metadata_bytes={max_instance_metadata_bytes}: {reason}"
                ),
            });
        }
        Err(error) => return Err(error),
    };
    let minimum_metadata_bytes = per_frame_estimate
        .checked_add(offset_table_bytes)
        .ok_or_else(|| Error::InvalidOptions {
            reason: "DICOM metadata estimate overflow".into(),
        })?;
    if minimum_metadata_bytes > max_instance_metadata_bytes {
        return Err(Error::InvalidOptions {
            reason: format!(
                "instance metadata estimate of at least {minimum_metadata_bytes} bytes exceeds max_instance_metadata_bytes={max_instance_metadata_bytes}"
            ),
        });
    }
    let frame_index = FrameIndexSpool::create(frame_index_spool_path(path))?;
    let output = PendingDicomOutput::create(path, overwrite)?;
    let file = output.reopen()?;
    let mut file = dicom_file_writer(file);
    object.remove_element(tags::EXTENDED_OFFSET_TABLE);
    object.remove_element(tags::EXTENDED_OFFSET_TABLE_LENGTHS);
    object.remove_element(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    if let Some(deferred) = deferred_lossy_compression.as_ref() {
        object.put(DataElement::new(
            tags::LOSSY_IMAGE_COMPRESSION,
            VR::CS,
            PrimitiveValue::from("01"),
        ));
        object.put(DataElement::new(
            tags::LOSSY_IMAGE_COMPRESSION_RATIO,
            VR::DS,
            PrimitiveValue::from(DEFERRED_LOSSY_RATIO_PLACEHOLDER),
        ));
        object.put(DataElement::new(
            tags::LOSSY_IMAGE_COMPRESSION_METHOD,
            VR::CS,
            PrimitiveValue::from(deferred.method),
        ));
    }
    let deferred_lossy_ratio_offset = if deferred_lossy_compression.is_some() {
        let mut prefix = object.clone();
        prefix.retain(|element| element.tag() <= tags::LOSSY_IMAGE_COMPRESSION_RATIO);
        let mut sink = io::sink();
        let mut counter = ExactFrameLengthWriter {
            inner: &mut sink,
            expected: u64::MAX,
            written: 0,
        };
        write_data_set(path, prefix, meta.clone(), &mut counter)?;
        Some(
            counter
                .written
                .checked_sub(DEFERRED_LOSSY_RATIO_PLACEHOLDER.len() as u64)
                .ok_or_else(|| Error::DicomWrite {
                    path: path.to_path_buf(),
                    message: "deferred lossy compression ratio prefix is truncated".into(),
                })?,
        )
    } else {
        None
    };
    write_data_set(path, object, meta, &mut file)?;
    let per_frame_bytes = per_frame_plan.write_to(&mut file, per_frame_budget)?;
    let extended_offset_table_locations = if use_basic_offset_table {
        None
    } else {
        let value_bytes = extended_offset_table_value_bytes(frame_count)?;
        Some(write_empty_extended_offset_tables(&mut file, value_bytes).map_err(io_error(path))?)
    };
    let metadata_bytes = per_frame_bytes
        .checked_add(offset_table_bytes)
        .ok_or_else(|| Error::InvalidOptions {
            reason: "DICOM metadata byte count overflow".into(),
        })?;
    let basic_offsets: &[u32] = if use_basic_offset_table { &[0] } else { &[] };
    write_encapsulated_pixel_data_header(&mut file, basic_offsets).map_err(io_error(path))?;

    let mut writer = StreamingPixelDataFrameWriter {
        path: path.to_path_buf(),
        output: &mut file,
        frame_count,
        frames_written: 0,
        frame_index,
        next_extended_offset: 0,
        streaming_write_duration: Duration::ZERO,
        total_raw_bytes: 0,
    };
    write_frames(&mut writer)?;
    let (mut report, mut frame_index) = writer.finish()?;
    report.metadata_bytes = metadata_bytes;
    if report.metadata_bytes > max_instance_metadata_bytes {
        return Err(Error::InvalidOptions {
            reason: "incremental DICOM metadata accounting exceeded max_instance_metadata_bytes"
                .into(),
        });
    }
    write_sequence_delimiter(&mut file).map_err(io_error(path))?;
    file.flush().map_err(io_error(output.path()))?;
    let patch_started = Instant::now();
    if let Some(locations) = extended_offset_table_locations {
        patch_extended_offset_tables_from_spool(
            &mut file,
            output.path(),
            locations,
            &mut frame_index,
        )?;
    }
    if let (Some(offset), Some(deferred)) = (
        deferred_lossy_ratio_offset,
        deferred_lossy_compression.as_ref(),
    ) {
        patch_deferred_lossy_ratio(
            &mut file,
            output.path(),
            offset,
            deferred.uncompressed_bytes,
            report.total_raw_bytes,
        )?;
    }
    flush_and_sync_dicom_writer(&mut file, output.path())?;
    if extended_offset_table_locations.is_some() || deferred_lossy_ratio_offset.is_some() {
        report.pixel_data_patch_duration = patch_started.elapsed();
    }
    drop(file);
    output.persist()?;
    Ok(report)
}

pub(super) fn write_dicom_object_with_pixel_data(
    path: &Path,
    object: InMemDicomObject,
    meta: FileMetaTableBuilder,
    overwrite: bool,
    write_pixel_data: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> Result<(), Error> {
    let output = PendingDicomOutput::create(path, overwrite)?;
    let file = output.reopen()?;
    let mut file = dicom_file_writer(file);
    write_data_set(path, object, meta, &mut file)?;
    write_pixel_data(&mut file).map_err(io_error(path))?;
    flush_and_sync_dicom_writer(&mut file, output.path())?;
    drop(file);
    output.persist()
}

/// Write `object` with one encapsulated frame, indexed by a Basic Offset
/// Table, publishing the file only once it is complete and synced.
pub(crate) fn write_single_frame_dicom_object(
    path: &Path,
    object: InMemDicomObject,
    meta: FileMetaTableBuilder,
    overwrite: bool,
    frame: &[u8],
) -> Result<(), Error> {
    let raw_len = checked_frame_len(frame.len())?;
    let padded_len = padded_fragment_len(raw_len)?;
    write_dicom_object_with_pixel_data(path, object, meta, overwrite, |file| {
        write_encapsulated_pixel_data_header(file, &[0])?;
        write_fragment(file, raw_len, padded_len, |file| file.write_all(frame))?;
        write_sequence_delimiter(file)
    })
}

/// Writes the File Meta Information and the Data Set of `object`.
fn write_data_set(
    path: &Path,
    object: InMemDicomObject,
    meta: FileMetaTableBuilder,
    output: &mut impl Write,
) -> Result<(), Error> {
    let failed = |message: String| Error::DicomWrite {
        path: path.to_path_buf(),
        message,
    };
    object
        .with_meta(meta)
        .map_err(|err| failed(err.to_string()))?
        .write_all(output)
        .map_err(|err| failed(err.to_string()))
}

/// One Fragment of encapsulated Pixel Data (PS3.5 A.4): its Item header,
/// the frame, and the pad byte that makes an odd length even.
fn write_fragment<W: Write>(
    output: &mut W,
    raw_len: u64,
    padded_len: u32,
    write_frame: impl FnOnce(&mut W) -> io::Result<()>,
) -> io::Result<()> {
    write_item_header(output, padded_len)?;
    write_frame(output)?;
    if raw_len != u64::from(padded_len) {
        output.write_all(&[0])?;
    }
    Ok(())
}

pub(super) fn dicom_file_writer(file: File) -> BufWriter<File> {
    BufWriter::with_capacity(DICOM_FILE_WRITE_BUFFER_BYTES, file)
}

#[cfg(test)]
pub(crate) fn write_encapsulated_pixel_data_from_frames(
    output: &mut impl Write,
    lengths: &[u64],
    mut write_frame: impl FnMut(usize, &mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    write_encapsulated_pixel_data_header(output, &[])?;
    for (idx, &raw_len) in lengths.iter().enumerate() {
        let padded_len = padded_fragment_len_io(raw_len)?;
        write_fragment(output, raw_len, padded_len, |output| {
            let mut exact = ExactFrameLengthWriter {
                inner: output,
                expected: raw_len,
                written: 0,
            };
            write_frame(idx, &mut exact)?;
            exact.finish()
        })?;
    }
    write_sequence_delimiter(output)
}

#[cfg(test)]
pub(crate) fn write_encapsulated_pixel_data_from_spool(
    output: &mut impl Write,
    spool: &mut (impl Read + Seek),
    fragments: &[SpooledPixelDataFragment],
) -> std::io::Result<()> {
    write_encapsulated_pixel_data_header(output, &[])?;
    let mut current_offset = 0u64;
    for fragment in fragments {
        if fragment.spool_offset < current_offset {
            spool.seek(SeekFrom::Start(fragment.spool_offset))?;
            current_offset = fragment.spool_offset;
        } else if fragment.spool_offset > current_offset {
            let gap = fragment.spool_offset - current_offset;
            let skipped = std::io::copy(&mut spool.by_ref().take(gap), &mut std::io::sink())?;
            if skipped != gap {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "spooled PixelData gap ended before next fragment",
                ));
            }
            current_offset = fragment.spool_offset;
        }
        write_item_header(output, fragment.padded_len)?;
        let mut limited = spool.by_ref().take(u64::from(fragment.padded_len));
        let copied = std::io::copy(&mut limited, output)?;
        if copied != u64::from(fragment.padded_len) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "spooled PixelData fragment ended before padded length",
            ));
        }
        current_offset = current_offset
            .checked_add(u64::from(fragment.padded_len))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "spooled PixelData fragment offset overflow",
                )
            })?;
    }
    write_sequence_delimiter(output)
}

fn write_encapsulated_pixel_data_header(
    output: &mut impl Write,
    basic_offsets: &[u32],
) -> std::io::Result<()> {
    write_long_element_header(output, tags::PIXEL_DATA, b"OB", u32::MAX)?;
    let value_bytes = u32::try_from(
        basic_offsets
            .len()
            .checked_mul(std::mem::size_of::<u32>())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "basic offset table length overflow",
                )
            })?,
    )
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "basic offset table exceeds the DICOM item length limit",
        )
    })?;
    write_item_header(output, value_bytes)?;
    for offset in basic_offsets {
        output.write_all(&offset.to_le_bytes())?;
    }
    Ok(())
}

pub(super) fn padded_fragment_len(raw_len: u64) -> Result<u32, Error> {
    let padded_len = raw_len
        .checked_add(raw_len % 2)
        .ok_or_else(|| Error::Unsupported {
            reason: "encoded frame padded length overflow".into(),
        })?;
    u32::try_from(padded_len).map_err(|_| Error::Unsupported {
        reason: "encoded frame exceeds DICOM fragment item length limit".into(),
    })
}

/// The offset of the Fragment after one of `padded_len` bytes at `offset`,
/// as the Extended Offset Table counts it: from the first Fragment's Item
/// tag, each Fragment preceded by its 8-byte Item header.
pub(super) fn following_fragment_offset(offset: u64, padded_len: u64) -> Result<u64, Error> {
    offset
        .checked_add(8)
        .and_then(|offset| offset.checked_add(padded_len))
        .ok_or_else(|| Error::Unsupported {
            reason: "extended offset table overflow".into(),
        })
}

pub(super) fn checked_frame_len(len: usize) -> Result<u64, Error> {
    u64::try_from(len).map_err(|_| Error::Unsupported {
        reason: "encoded frame length exceeds u64".into(),
    })
}

#[cfg(test)]
fn padded_fragment_len_io(raw_len: u64) -> io::Result<u32> {
    padded_fragment_len(raw_len).map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))
}

/// The Value Length of an Extended Offset Table of `frame_count` 64-bit
/// entries.
fn extended_offset_table_value_bytes(frame_count: usize) -> Result<u32, Error> {
    let value_bytes = u64::try_from(frame_count)
        .ok()
        .and_then(|count| count.checked_mul(std::mem::size_of::<u64>() as u64))
        .ok_or_else(|| Error::InvalidOptions {
            reason: "extended offset table metadata estimate overflow".into(),
        })?;
    u32::try_from(value_bytes).map_err(|_| Error::InvalidOptions {
        reason: "extended offset table value exceeds the DICOM element length limit".into(),
    })
}

/// The bytes of the Extended Offset Table and its Lengths, each a 12-byte
/// element header and one 64-bit entry per frame; a single frame is indexed
/// by the Basic Offset Table instead.
fn extended_offset_table_encoded_bytes(frame_count: usize) -> Result<u64, Error> {
    if frame_count == 1 {
        return Ok(0);
    }
    let value_bytes = u64::from(extended_offset_table_value_bytes(frame_count)?);
    Ok(value_bytes * 2 + 24)
}

pub(crate) fn extended_offset_table_metadata_bytes(frame_count: u32) -> Result<u64, Error> {
    let frame_count = usize::try_from(frame_count).map_err(|_| Error::InvalidOptions {
        reason: "DICOM frame count exceeds platform addressable memory".into(),
    })?;
    extended_offset_table_encoded_bytes(frame_count)
}

/// Reserves the Extended Offset Table and its Lengths, zero-filled, to be
/// patched once the frames are written.
fn write_empty_extended_offset_tables(
    output: &mut (impl Write + Seek),
    value_bytes: u32,
) -> io::Result<ExtendedOffsetTableLocations> {
    let offset_table_value_offset =
        write_empty_ov_element(output, tags::EXTENDED_OFFSET_TABLE, value_bytes)?;
    let length_table_value_offset =
        write_empty_ov_element(output, tags::EXTENDED_OFFSET_TABLE_LENGTHS, value_bytes)?;
    Ok(ExtendedOffsetTableLocations {
        offset_table_value_offset,
        length_table_value_offset,
    })
}

fn write_empty_ov_element(
    output: &mut (impl Write + Seek),
    tag: Tag,
    value_len: u32,
) -> io::Result<u64> {
    write_long_element_header(output, tag, b"OV", value_len)?;
    let value_offset = output.stream_position()?;
    write_zero_bytes(output, u64::from(value_len))?;
    Ok(value_offset)
}

fn write_zero_bytes(output: &mut impl Write, mut count: u64) -> io::Result<()> {
    const ZERO_CHUNK: [u8; 8192] = [0; 8192];
    while count != 0 {
        let len = usize::try_from(count.min(ZERO_CHUNK.len() as u64)).unwrap();
        output.write_all(&ZERO_CHUNK[..len])?;
        count -= len as u64;
    }
    Ok(())
}

fn patch_extended_offset_tables_from_spool(
    file: &mut BufWriter<File>,
    path: &Path,
    locations: ExtendedOffsetTableLocations,
    frame_index: &mut FrameIndexSpool,
) -> Result<(), Error> {
    let mut patch = |value_offset: u64, entry: fn(FrameIndexRecord) -> u64| {
        file.seek(SeekFrom::Start(value_offset))
            .map_err(io_error(path))?;
        frame_index.replay(|record| {
            file.write_all(&entry(record).to_le_bytes())
                .map_err(io_error(path))
        })
    };
    patch(locations.offset_table_value_offset, |record| {
        record.extended_offset
    })?;
    patch(locations.length_table_value_offset, |record| record.raw_len)
}

fn patch_deferred_lossy_ratio(
    file: &mut BufWriter<File>,
    path: &Path,
    value_offset: u64,
    uncompressed_bytes: u64,
    compressed_bytes: u64,
) -> Result<(), Error> {
    let history = crate::lossy::LossyCompressionHistory::from_byte_counts(
        crate::lossy::JPEG_BASELINE_METHOD,
        uncompressed_bytes,
        compressed_bytes,
    )?;
    let ratio = format_ds(history.stages()[0].ratio());
    if ratio.len() > DEFERRED_LOSSY_RATIO_PLACEHOLDER.len() {
        return Err(Error::Metadata {
            reason: "deferred lossy compression ratio exceeds the reserved DICOM DS value length"
                .into(),
        });
    }
    let mut padded = [b' '; DEFERRED_LOSSY_RATIO_PLACEHOLDER.len()];
    padded[..ratio.len()].copy_from_slice(ratio.as_bytes());
    file.seek(SeekFrom::Start(value_offset))
        .and_then(|_| file.write_all(&padded))
        .map_err(io_error(path))
}

#[derive(Clone, Copy)]
struct ExtendedOffsetTableLocations {
    offset_table_value_offset: u64,
    length_table_value_offset: u64,
}
