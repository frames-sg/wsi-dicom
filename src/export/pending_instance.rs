//! Codec-neutral output of one pyramid instance: where it is written, the
//! spool its frames are encoded into, and the streamed DICOM write.

use std::time::Instant;

use wsi_rs::Slide;

use super::icc_profile::ResolvedIccProfile;
use super::j2k_policy::lossless_j2k_use_direct_pixel_data;
use super::lossy_provenance::{instance_lossy_history, source_lossy_history};
use super::tile_grid::TileGrid;
use super::InstanceExportContext;
use crate::error::Error;
use crate::instance_context::{DicomInstanceContext, InstanceDicomObjectParams};
use crate::lossy::{LossyCompressionAccumulator, LossyCompressionHistory};
use crate::report::{ExportMetrics, InstanceReport};
use crate::request::ExportRequest;
use crate::tile::PixelProfile;
use crate::writer::{
    unique_spool_path, write_dicom_object_with_streamed_pixel_data, BufferedPixelDataSink,
    DeferredLossyCompression, FrameGrid, PixelDataSink, StreamedDicomWritePlan,
    StreamingPixelDataFrameWriter,
};

/// Where one instance is written and how its frames are laid out.
pub(super) struct InstanceOutput<'a> {
    pub(super) export: InstanceExportContext<'a>,
    pub(super) context: DicomInstanceContext,
    pub(super) frame_grid: FrameGrid,
    pub(super) frame_count: u32,
}

/// What encoding an instance's frames established about its pixels.
pub(super) struct InstancePixels {
    pub(super) profile: PixelProfile,
    pub(super) icc_profile: ResolvedIccProfile,
    pub(super) lossy_compression: LossyCompressionHistory,
    /// A lossy stage whose ratio is known only once the frames are written.
    pub(super) deferred_lossy_compression: Option<DeferredLossyCompression>,
    pub(super) metrics: ExportMetrics,
}

impl InstanceOutput<'_> {
    /// Build the instance's DICOM object and write it, streaming the frames
    /// from `frames`.
    pub(super) fn write(
        &self,
        pixels: InstancePixels,
        frames: impl FnOnce(&mut StreamingPixelDataFrameWriter<'_>) -> Result<(), Error>,
    ) -> Result<InstanceReport, Error> {
        let InstanceExportContext {
            options,
            metadata,
            identity,
            instance_number,
            per_frame_plan,
            ..
        } = self.export;
        let InstancePixels {
            profile,
            icc_profile,
            lossy_compression,
            deferred_lossy_compression,
            mut metrics,
        } = pixels;
        let transfer_syntax_uid = options.semantics.transfer_syntax.uid();
        let per_frame_plan = self.context.per_frame_plan(
            self.frame_count,
            self.frame_grid,
            per_frame_plan.cloned(),
        )?;
        let object = self.context.build_dicom_object(InstanceDicomObjectParams {
            metadata,
            study_uid: identity.study_uid(),
            specimen_uid: identity.specimen_uid(),
            instance_number,
            frame_grid: self.frame_grid,
            frame_count: self.frame_count,
            profile,
            icc_profile: icc_profile.bytes.as_deref(),
            lossy_compression,
            sparse: per_frame_plan.is_sparse(),
        })?;
        let write_started = Instant::now();
        let streamed = write_dicom_object_with_streamed_pixel_data(
            &self.context.path,
            StreamedDicomWritePlan {
                object,
                meta: self.context.file_meta(transfer_syntax_uid),
                overwrite: options.semantics.overwrite,
                per_frame_plan,
                max_instance_metadata_bytes: options.resources.max_instance_metadata_bytes,
                frame_count: self.frame_count as usize,
                deferred_lossy_compression,
            },
            frames,
        )?;
        metrics.record_streaming_write_duration(streamed.streaming_write_duration);
        metrics.record_pixel_data_patch_duration(streamed.pixel_data_patch_duration);
        metrics.record_write_duration(write_started.elapsed());

        Ok(self.context.report(
            transfer_syntax_uid,
            self.frame_count,
            icc_profile.report,
            metrics,
        ))
    }
}

/// A square-tiled instance while its frames encode: they are pushed to
/// `pixel_data` in frame order and written once the instance is complete.
pub(super) struct InstanceSpool<'a> {
    pub(super) output: InstanceOutput<'a>,
    pub(super) grid: TileGrid,
    pub(super) pixel_data: BufferedPixelDataSink,
    declared_lossy_compression: LossyCompressionHistory,
}

impl<'a> InstanceSpool<'a> {
    pub(super) fn begin(
        slide: &Slide,
        request: &ExportRequest,
        export: InstanceExportContext<'a>,
    ) -> Result<Self, Error> {
        let grid = TileGrid::for_level(export.options, export.level)?;
        let frame_count = export.frame_count(grid.frame_count_u32()?);
        let context = export.dicom_context(slide, request)?;
        let declared_lossy_compression = source_lossy_history(slide, export.coordinate)?;
        let pixel_data = BufferedPixelDataSink::create(
            unique_spool_path(&context.path),
            frame_count as usize,
            lossless_j2k_use_direct_pixel_data(
                frame_count,
                grid.tile_size,
                rayon::current_num_threads(),
            ),
        )?;
        Ok(Self {
            output: InstanceOutput {
                export,
                context,
                frame_grid: grid.frame_grid(),
                frame_count,
            },
            grid,
            pixel_data,
            declared_lossy_compression,
        })
    }

    /// Close the spool once every frame is pushed. `pixel_profile` is the
    /// profile the frames share, `source_lossy` the stored bytes of the lossy
    /// source frames and `target_lossy` the lossy frames this export encoded.
    pub(super) fn finish(
        self,
        slide: &Slide,
        request: &ExportRequest,
        pixel_profile: Option<PixelProfile>,
        source_lossy: LossyCompressionAccumulator,
        target_lossy: LossyCompressionAccumulator,
        metrics: ExportMetrics,
    ) -> Result<PendingLosslessInstance<'a>, Error> {
        let profile = pixel_profile.ok_or_else(|| Error::Unsupported {
            reason: "slide level produced no frames".into(),
        })?;
        let icc_profile = self.output.export.resolve_icc(slide, request, profile)?;
        let lossy_compression =
            instance_lossy_history(self.declared_lossy_compression, source_lossy, target_lossy)?;
        Ok(PendingLosslessInstance {
            output: self.output,
            pixels: InstancePixels {
                profile,
                icc_profile,
                lossy_compression,
                deferred_lossy_compression: None,
                metrics,
            },
            pixel_data: self.pixel_data,
        })
    }
}

pub(super) struct PendingLosslessInstance<'a> {
    output: InstanceOutput<'a>,
    pixels: InstancePixels,
    pixel_data: BufferedPixelDataSink,
}

impl PendingLosslessInstance<'_> {
    pub(super) fn finish(self) -> Result<InstanceReport, Error> {
        let Self {
            output,
            pixels,
            mut pixel_data,
        } = self;
        output.write(pixels, |writer| pixel_data.stream_frames_to(writer))
    }
}
