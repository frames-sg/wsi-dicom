mod background_spool;
mod encoding;
mod frame_index;
mod functional_groups;
mod object_construction;
mod persistence;
mod pixel_data;
mod pixel_sink;
mod pixel_storage;
mod spool_path;

#[cfg(test)]
use crate::icc::{synthetic_display_p3_icc_profile, synthetic_srgb_icc_profile};
pub(crate) use crate::lossy::LossyCompressionHistory;
#[cfg(test)]
use background_spool::BackgroundPixelDataSpool;
#[cfg(test)]
use encoding::format_ds;
#[cfg(test)]
use frame_index::FrameIndexSpool;
#[cfg(test)]
use functional_groups::{checked_dimension_index_value, per_frame_items};
pub(crate) use functional_groups::{FrameGrid, PerFrameFunctionalGroupsPlan};
pub(crate) use object_construction::{
    build_dicom_object, DicomObjectIdentifiers, DicomObjectParams,
};
#[cfg(any(test, feature = "bench-internals"))]
pub(crate) use pixel_data::pixel_data_offsets_from_lengths;
#[cfg(test)]
use pixel_data::{
    dicom_file_writer, write_dicom_object_with_pixel_data, DICOM_FILE_WRITE_BUFFER_BYTES,
};
pub(crate) use pixel_data::{
    extended_offset_table_metadata_bytes, write_dicom_object_with_streamed_pixel_data,
    write_single_frame_dicom_object, DeferredLossyCompression, StreamedDicomWritePlan,
    StreamingPixelDataFrameWriter,
};
#[cfg(test)]
pub(crate) use pixel_data::{
    write_encapsulated_pixel_data_from_frames, write_encapsulated_pixel_data_from_spool,
    SpooledPixelDataFragment,
};
pub(crate) use pixel_sink::{BufferedPixelDataSink, PixelDataSink};
#[cfg(test)]
pub(crate) use pixel_storage::{write_dicom_object_with_spooled_pixel_data, PixelDataSpool};
pub(crate) use spool_path::{remove_spool, unique_spool_path};

#[cfg(test)]
mod tests;
