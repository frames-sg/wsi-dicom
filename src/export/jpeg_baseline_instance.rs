use wsi_rs::Slide;

use super::frame_region::decoded_frame_bytes;
use super::jpeg_baseline::{jpeg_baseline_route_frame_geometry, JpegBaselineFrameGeometry};
use super::jpeg_baseline_frames::{prepare_jpeg_frames, PreparedJpegFrames};
use super::jpeg_passthrough::{
    try_prepare_direct_jpeg_passthrough, DirectJpegPassthroughFrameWriter,
    DirectJpegPassthroughStart,
};
use super::lossy_provenance::instance_lossy_history;
use super::pending_instance::{InstanceOutput, InstancePixels};
use super::tile_grid::checked_frame_count_u32;
use super::{InstanceExportContext, DIRECT_JPEG_PASSTHROUGH_WRITE_CHUNK_FRAMES};
use crate::error::{io_error, Error};
use crate::lossy::JPEG_BASELINE_METHOD;
use crate::report::{ExportMetrics, InstanceReport};
use crate::request::ExportRequest;
use crate::writer::{
    unique_spool_path, DeferredLossyCompression, LossyCompressionHistory,
    StreamingPixelDataFrameWriter,
};

pub(super) fn export_jpeg_passthrough_instance(
    slide: &Slide,
    request: &ExportRequest,
    export: InstanceExportContext<'_>,
) -> Result<InstanceReport, Error> {
    let geometry = jpeg_baseline_route_frame_geometry(
        slide,
        export.level,
        export.coordinate,
        export.options.semantics.tile_size,
    )?;
    let frame_count = export.frame_count(checked_frame_count_u32(
        geometry.tiles_across,
        geometry.tiles_down,
    )?);
    let output = JpegInstanceOutput {
        source_path: &request.source_path,
        source_metadata: std::fs::metadata(&request.source_path)
            .map_err(io_error(&request.source_path))?,
        instance: InstanceOutput {
            export,
            context: export.dicom_context(slide, request)?,
            frame_grid: geometry.frame_grid(),
            frame_count,
        },
    };
    let declared_lossy_compression =
        super::lossy_provenance::source_lossy_history(slide, export.coordinate)?;
    let direct_start = try_prepare_direct_jpeg_passthrough(
        slide,
        export.coordinate,
        export.level,
        geometry,
        crate::writer::PerFrameFunctionalGroupsPlan::grid_frame(export.per_frame_plan, 0),
    )?;
    if let Some(start) = direct_start {
        if let Some(report) = export_direct(
            slide,
            request,
            &output,
            geometry,
            start,
            declared_lossy_compression.clone(),
        )? {
            return Ok(report);
        }
    }
    let PreparedJpegFrames {
        mut spool,
        profile,
        metrics,
        source_lossy,
        target_lossy,
    } = prepare_jpeg_frames(
        slide,
        export,
        geometry,
        unique_spool_path(&output.instance.context.path),
    )?;
    let pixels = InstancePixels {
        profile,
        icc_profile: export.resolve_icc(slide, request, profile)?,
        lossy_compression: instance_lossy_history(
            declared_lossy_compression,
            source_lossy,
            target_lossy,
        )?,
        deferred_lossy_compression: None,
        metrics,
    };
    output.write(pixels, |writer| {
        spool.stream_frames_to(writer, |index| {
            let index = crate::writer::PerFrameFunctionalGroupsPlan::grid_frame(
                export.per_frame_plan,
                index,
            );
            let raw = super::jpeg_passthrough::read_raw_jpeg_passthrough_tile(
                slide,
                export.coordinate,
                geometry,
                index,
            )?
            .ok_or_else(|| Error::SlideRead {
                message: format!("JPEG source frame {index} is no longer passthrough-eligible"),
            })?;
            if super::pixel_profile_from_raw_jpeg_tile(&raw)? != profile {
                return Err(Error::SlideRead {
                    message: format!("JPEG source frame {index} profile changed after planning"),
                });
            }
            Ok(raw.into_data())
        })
    })
}

fn export_direct(
    slide: &Slide,
    request: &ExportRequest,
    output: &JpegInstanceOutput<'_>,
    geometry: JpegBaselineFrameGeometry,
    start: DirectJpegPassthroughStart,
    declared_lossy: LossyCompressionHistory,
) -> Result<Option<InstanceReport>, Error> {
    let export = output.instance.export;
    let icc_profile = export.resolve_icc(slide, request, start.profile)?;
    let mut metrics = ExportMetrics::default();
    let frame_count = output.instance.frame_count as usize;
    for _ in 0..frame_count {
        metrics.record_passthrough_frame();
        metrics.record_pixel_profile(start.profile);
    }
    let (lossy_compression, deferred_lossy_compression) = if declared_lossy.is_empty() {
        let uncompressed_bytes =
            decoded_frame_bytes(geometry.frame_columns, geometry.frame_rows, start.profile)?
                .checked_mul(u64::from(output.instance.frame_count))
                .ok_or_else(|| Error::Metadata {
                    reason: "direct JPEG passthrough uncompressed byte count overflow".into(),
                })?;
        (
            LossyCompressionHistory::default(),
            Some(DeferredLossyCompression {
                method: JPEG_BASELINE_METHOD,
                uncompressed_bytes,
            }),
        )
    } else {
        (declared_lossy, None)
    };
    let chunk_byte_budget =
        usize::try_from(export.options.resources.max_prepared_frame_bytes).unwrap_or(usize::MAX);
    let pixels = InstancePixels {
        profile: start.profile,
        icc_profile,
        lossy_compression,
        deferred_lossy_compression,
        metrics,
    };
    let mut source = DirectJpegPassthroughFrameWriter::new(
        slide,
        export.coordinate,
        geometry,
        export.per_frame_plan,
        frame_count,
        start,
        DIRECT_JPEG_PASSTHROUGH_WRITE_CHUNK_FRAMES,
        chunk_byte_budget,
    );
    let result = output.write(pixels, |writer| {
        for index in 0..frame_count {
            let bytes = source
                .frame_len(index)
                .map_err(io_error(&output.instance.context.path))?;
            writer.push_frame_with(bytes, |destination| source.write_frame(index, destination))?;
        }
        Ok(())
    });
    match result {
        Ok(report) => Ok(Some(report)),
        Err(_) if source.became_ineligible() => Ok(None),
        Err(error) => Err(error),
    }
}

/// A JPEG Baseline instance and the source file state its copied frames
/// depend on.
struct JpegInstanceOutput<'a> {
    instance: InstanceOutput<'a>,
    source_path: &'a std::path::Path,
    source_metadata: std::fs::Metadata,
}

impl JpegInstanceOutput<'_> {
    /// Write the instance, refusing a source file that changed before or
    /// while `frames` read from it.
    fn write(
        &self,
        pixels: InstancePixels,
        frames: impl FnOnce(&mut StreamingPixelDataFrameWriter<'_>) -> Result<(), Error>,
    ) -> Result<InstanceReport, Error> {
        self.instance.write(pixels, |writer| {
            self.check_source_unchanged()?;
            frames(writer)?;
            self.check_source_unchanged()
        })
    }

    fn check_source_unchanged(&self) -> Result<(), Error> {
        let current = std::fs::metadata(self.source_path).map_err(io_error(self.source_path))?;
        let unchanged = current.len() == self.source_metadata.len()
            && current.modified().map_err(io_error(self.source_path))?
                == self
                    .source_metadata
                    .modified()
                    .map_err(io_error(self.source_path))?;
        #[cfg(unix)]
        let unchanged = {
            use std::os::unix::fs::MetadataExt;
            unchanged
                && current.dev() == self.source_metadata.dev()
                && current.ino() == self.source_metadata.ino()
        };
        if !unchanged {
            return Err(Error::SlideRead {
                message: format!(
                    "JPEG source {} changed during export",
                    self.source_path.display()
                ),
            });
        }
        Ok(())
    }
}
