//! Ordered JPEG frame routing, encoding and spool ownership.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use j2k_jpeg::JpegBackend;
use wsi_rs::Slide;

use super::frame_region::decoded_frame_bytes;
use super::jpeg_baseline::{
    encode_blank_jpeg_baseline_frame, raw_rgb_passthrough_has_no_geometry_fallback,
    JpegBaselineFrameGeometry, JpegBaselineFrameLocation, JpegBaselinePlannedFrame,
};
use super::jpeg_baseline_pipeline::{
    jpeg_backend_uses_device, jpeg_baseline_fallback_run, plan_jpeg_baseline_row,
    prepare_jpeg_baseline_fallback_batch, record_compressed_source_reencodes,
    record_jpeg_retile_rejections, take_jpeg_baseline_fallback_frame, EncodedJpegBaselineFrame,
    JpegBaselineCpuEncodeSettings, JpegBaselineFallbackBatchRequest, JpegBaselineRowPlanRequest,
};
use super::jpeg_frame_spool::JpegFrameSpool;
use super::route_plan::{incompatible_frame_route, PlannedFrameRoute, RouteExecutionContext};
use super::{ensure_consistent_pixel_profile, InstanceExportContext};
use crate::error::Error;
use crate::lossy::{LossyCompressionAccumulator, LossyCompressionByteCounts, JPEG_BASELINE_METHOD};
use crate::options::NormalizedExportOptions;
use crate::report::ExportMetrics;
use crate::tile::PixelProfile;
use crate::writer::PerFrameFunctionalGroupsPlan;

#[cfg(all(feature = "metal", target_os = "macos"))]
use super::metal_input::MetalInputTileReader;

pub(super) struct PreparedJpegFrames {
    pub(super) spool: JpegFrameSpool,
    pub(super) profile: PixelProfile,
    pub(super) metrics: ExportMetrics,
    pub(super) source_lossy: LossyCompressionAccumulator,
    pub(super) target_lossy: LossyCompressionAccumulator,
}

/// How one frame walk words a pixel profile that changes between frames, by
/// the route of the frame that changed it.
pub(super) struct JpegProfileMismatchReasons {
    pub(super) passthrough: &'static str,
    pub(super) retile: &'static str,
    pub(super) blank: &'static str,
    pub(super) encoded: &'static str,
}

/// What a JPEG Baseline frame walk keeps of the frames it routes. The
/// default keeps nothing, which leaves a walk that only measures routes.
pub(super) trait JpegFrameSink {
    const PROFILE_CHANGED: JpegProfileMismatchReasons;

    /// A frame kept in its source encoding: `stored` when the source holds
    /// exactly these bytes, else a lossless retile of source frames.
    fn source_frame(
        &mut self,
        _data: &[u8],
        _uncompressed_bytes: u64,
        _stored: bool,
        _metrics: &mut ExportMetrics,
    ) -> Result<(), Error> {
        Ok(())
    }

    /// The stored JPEG behind a frame that is decoded and re-encoded.
    fn reencoded_source(&mut self, _source: &LossyCompressionByteCounts) -> Result<(), Error> {
        Ok(())
    }

    fn encoded_frame(
        &mut self,
        _data: &[u8],
        _profile: PixelProfile,
        _metrics: &mut ExportMetrics,
    ) -> Result<(), Error> {
        Ok(())
    }
}

/// The export's sink: every frame goes to the spool in order, and the bytes
/// of the source's and this export's lossy stages are counted.
struct SpooledJpegFrames {
    spool: JpegFrameSpool,
    geometry: JpegBaselineFrameGeometry,
    source_lossy: LossyCompressionAccumulator,
    target_lossy: LossyCompressionAccumulator,
}

impl JpegFrameSink for SpooledJpegFrames {
    const PROFILE_CHANGED: JpegProfileMismatchReasons = JpegProfileMismatchReasons {
        passthrough: "JPEG passthrough pixel profile changed across frames",
        retile: "JPEG retile pixel profile changed across frames",
        blank: "blank JPEG Baseline pixel profile changed across frames",
        encoded: "JPEG Baseline pixel profile changed across frames",
    };

    fn source_frame(
        &mut self,
        data: &[u8],
        uncompressed_bytes: u64,
        stored: bool,
        metrics: &mut ExportMetrics,
    ) -> Result<(), Error> {
        self.source_lossy
            .observe_encoded_frame(JPEG_BASELINE_METHOD, uncompressed_bytes, data)?;
        let started = Instant::now();
        if stored {
            self.spool.push_source_frame(data)?;
        } else {
            self.spool.push_frame(data)?;
        }
        metrics.record_write_duration(started.elapsed());
        Ok(())
    }

    fn reencoded_source(&mut self, source: &LossyCompressionByteCounts) -> Result<(), Error> {
        self.source_lossy.observe(source)
    }

    fn encoded_frame(
        &mut self,
        data: &[u8],
        profile: PixelProfile,
        metrics: &mut ExportMetrics,
    ) -> Result<(), Error> {
        self.target_lossy.observe_encoded_frame(
            JPEG_BASELINE_METHOD,
            decoded_frame_bytes(
                self.geometry.frame_columns,
                self.geometry.frame_rows,
                profile,
            )?,
            data,
        )?;
        let started = Instant::now();
        self.spool.push_frame(data)?;
        metrics.record_write_duration(started.elapsed());
        Ok(())
    }
}

/// Routes the planned frames of a JPEG Baseline level in frame order. Copied
/// and retiled frames go to the sink as stored; blank and decoded frames are
/// encoded first.
pub(super) struct JpegFrameRouter<'a, S> {
    slide: &'a Slide,
    options: &'a NormalizedExportOptions,
    level: &'a wsi_rs::Level,
    location: JpegBaselineFrameLocation,
    geometry: JpegBaselineFrameGeometry,
    per_frame_plan: Option<&'a PerFrameFunctionalGroupsPlan>,
    route_context: RouteExecutionContext,
    allow_raw_rgb_passthrough: bool,
    blank_jpeg_cache: Option<(Vec<u8>, Duration)>,
    #[cfg(all(feature = "metal", target_os = "macos"))]
    metal_input: MetalInputTileReader,
    pixel_profile: Option<PixelProfile>,
    pub(super) metrics: ExportMetrics,
    sink: S,
}

pub(super) fn prepare_jpeg_frames(
    slide: &Slide,
    export: InstanceExportContext<'_>,
    geometry: JpegBaselineFrameGeometry,
    spool_path: PathBuf,
) -> Result<PreparedJpegFrames, Error> {
    let sink = SpooledJpegFrames {
        spool: JpegFrameSpool::create(spool_path)?,
        geometry,
        source_lossy: LossyCompressionAccumulator::default(),
        target_lossy: LossyCompressionAccumulator::default(),
    };
    let mut router = JpegFrameRouter::new(
        slide,
        export.options,
        export.level,
        export.coordinate,
        geometry,
        export.per_frame_plan,
        sink,
    );
    for row in 0..geometry.tiles_down {
        router.route_row(row, geometry.tiles_across)?;
    }
    let profile = router.pixel_profile.ok_or_else(|| Error::Unsupported {
        reason: "slide level produced no frames".into(),
    })?;
    let SpooledJpegFrames {
        mut spool,
        source_lossy,
        target_lossy,
        ..
    } = router.sink;
    spool.finish_preparation()?;
    Ok(PreparedJpegFrames {
        spool,
        profile,
        metrics: router.metrics,
        source_lossy,
        target_lossy,
    })
}

impl<'a, S: JpegFrameSink> JpegFrameRouter<'a, S> {
    pub(super) fn new(
        slide: &'a Slide,
        options: &'a NormalizedExportOptions,
        level: &'a wsi_rs::Level,
        location: JpegBaselineFrameLocation,
        geometry: JpegBaselineFrameGeometry,
        per_frame_plan: Option<&'a PerFrameFunctionalGroupsPlan>,
        sink: S,
    ) -> Self {
        Self {
            slide,
            options,
            level,
            location,
            geometry,
            per_frame_plan,
            route_context: RouteExecutionContext::new(
                options.semantics.transfer_syntax,
                options.execution.encode_backend,
            ),
            allow_raw_rgb_passthrough: raw_rgb_passthrough_has_no_geometry_fallback(
                slide, level, location, geometry,
            ),
            blank_jpeg_cache: None,
            #[cfg(all(feature = "metal", target_os = "macos"))]
            metal_input: MetalInputTileReader::new(
                options.execution.encode_backend,
                options.execution.source_device_decode,
            ),
            pixel_profile: None,
            metrics: ExportMetrics::default(),
            sink,
        }
    }

    /// Plan and route the first `tile_count` frames of grid row `row`.
    pub(super) fn route_row(&mut self, row: u64, tile_count: u64) -> Result<(), Error> {
        let row_plan = plan_jpeg_baseline_row(
            self.slide,
            JpegBaselineRowPlanRequest {
                level: self.level,
                per_frame_plan: self.per_frame_plan,
                location: self.location,
                row,
                tile_count,
                grid: self.geometry.frame_grid(),
                allow_raw_rgb_passthrough: self.allow_raw_rgb_passthrough,
                pixel_reencode: self.options.semantics.pixel_reencode,
            },
        )?;
        record_jpeg_retile_rejections(&mut self.metrics, &row_plan.retile_rejections);
        self.route_frames(&row_plan.frames, row)
    }

    fn route_frames(
        &mut self,
        planned: &[JpegBaselinePlannedFrame],
        row: u64,
    ) -> Result<(), Error> {
        let mut index = 0;
        while index < planned.len() {
            match planned[index].route_decision(self.route_context).route {
                route @ (PlannedFrameRoute::JpegPassthrough | PlannedFrameRoute::JpegRetile) => {
                    self.source_frame(&planned[index], route)?
                }
                PlannedFrameRoute::Blank => self.blank(&planned[index])?,
                PlannedFrameRoute::JpegCpuEncode | PlannedFrameRoute::JpegDeviceEncodeCandidate => {
                    index = self.fallback(planned, index, row)?;
                    continue;
                }
                route => return Err(incompatible_frame_route("JPEG", route)),
            }
            index += 1;
        }
        Ok(())
    }

    fn source_frame(
        &mut self,
        frame: &JpegBaselinePlannedFrame,
        route: PlannedFrameRoute,
    ) -> Result<(), Error> {
        let (data, profile, uncompressed_bytes, retile_duration, changed_profile) =
            match (route, frame) {
                (
                    PlannedFrameRoute::JpegPassthrough,
                    JpegBaselinePlannedFrame::Passthrough {
                        data,
                        profile,
                        uncompressed_bytes,
                    },
                ) => (
                    data,
                    profile,
                    uncompressed_bytes,
                    None,
                    S::PROFILE_CHANGED.passthrough,
                ),
                (
                    PlannedFrameRoute::JpegRetile,
                    JpegBaselinePlannedFrame::Retile {
                        data,
                        profile,
                        uncompressed_bytes,
                        retile_duration,
                    },
                ) => (
                    data,
                    profile,
                    uncompressed_bytes,
                    Some(*retile_duration),
                    S::PROFILE_CHANGED.retile,
                ),
                _ => return Err(incompatible_frame_route("JPEG", route)),
            };
        ensure_consistent_pixel_profile(&mut self.pixel_profile, *profile, changed_profile)?;
        self.sink.source_frame(
            data,
            *uncompressed_bytes,
            route == PlannedFrameRoute::JpegPassthrough,
            &mut self.metrics,
        )?;
        if let Some(duration) = retile_duration {
            self.metrics.record_jpeg_retile_baseline_frame(duration);
        } else {
            self.metrics.record_passthrough_frame();
        }
        self.metrics.record_pixel_profile(*profile);
        Ok(())
    }

    fn blank(&mut self, frame: &JpegBaselinePlannedFrame) -> Result<(), Error> {
        let JpegBaselinePlannedFrame::Blank {
            profile,
            uncompressed_bytes,
        } = frame
        else {
            return Err(incompatible_frame_route("JPEG", PlannedFrameRoute::Blank));
        };
        let (data, encode_duration) = encode_blank_jpeg_baseline_frame(
            self.geometry.frame_columns,
            self.geometry.frame_rows,
            self.options.semantics.jpeg_quality,
            self.options.semantics.jpeg_optimize_huffman,
            *uncompressed_bytes,
            &mut self.blank_jpeg_cache,
        )?;
        ensure_consistent_pixel_profile(
            &mut self.pixel_profile,
            *profile,
            S::PROFILE_CHANGED.blank,
        )?;
        self.sink
            .encoded_frame(&data, *profile, &mut self.metrics)?;
        self.metrics.record_cpu_input();
        self.metrics.record_pixel_profile(*profile);
        self.metrics.record_transcode_route(false, false);
        self.metrics.record_jpeg_decode_fallback();
        self.metrics.record_jpeg_cpu_encode(encode_duration);

        Ok(())
    }

    fn fallback(
        &mut self,
        planned: &[JpegBaselinePlannedFrame],
        index: usize,
        _row: u64,
    ) -> Result<usize, Error> {
        if !matches!(planned[index], JpegBaselinePlannedFrame::Fallback { .. }) {
            return Err(incompatible_frame_route(
                "JPEG",
                planned[index].route_decision(self.route_context).route,
            ));
        }
        let start_index = index;
        let (next_index, fallback_frames) = jpeg_baseline_fallback_run(planned, index);
        record_compressed_source_reencodes(&mut self.metrics, &planned[start_index..next_index]);
        for frame in &planned[start_index..next_index] {
            let JpegBaselinePlannedFrame::Fallback {
                source_lossy_compression: source_history,
                ..
            } = frame
            else {
                continue;
            };
            if let Some(source) = source_history {
                self.sink.reencoded_source(source)?;
            }
        }

        let mut fallback_batch = prepare_jpeg_baseline_fallback_batch(
            JpegBaselineFallbackBatchRequest {
                slide: self.slide,
                level: self.level,
                location: self.location,
                #[cfg(all(feature = "metal", target_os = "macos"))]
                row: _row,
                frames: &fallback_frames,
                encode_backend: self.options.execution.encode_backend,
                settings: JpegBaselineCpuEncodeSettings {
                    frame_columns: self.geometry.frame_columns,
                    frame_rows: self.geometry.frame_rows,
                    jpeg_quality: self.options.semantics.jpeg_quality,
                    optimize_huffman: self.options.semantics.jpeg_optimize_huffman,
                    max_prepared_frame_bytes: self.options.resources.max_prepared_frame_bytes,
                },
            },
            #[cfg(all(feature = "metal", target_os = "macos"))]
            &mut self.metal_input,
            &mut self.metrics,
        )?;

        for (idx, metal_encoded) in fallback_batch.metal_run.frames.iter_mut().enumerate() {
            let frame = take_jpeg_baseline_fallback_frame(
                metal_encoded,
                &mut fallback_batch.cpu_batch_results[idx],
                self.options.execution.encode_backend,
            )?;
            ensure_consistent_pixel_profile(
                &mut self.pixel_profile,
                frame.profile,
                S::PROFILE_CHANGED.encoded,
            )?;
            self.accept_fallback_frame(frame)?;
        }
        Ok(next_index)
    }

    fn accept_fallback_frame(&mut self, frame: EncodedJpegBaselineFrame) -> Result<(), Error> {
        let EncodedJpegBaselineFrame {
            encoded,
            profile,
            input_decode_duration,
            compose_duration,
            encode_duration,
        } = frame;
        self.sink
            .encoded_frame(&encoded.data, profile, &mut self.metrics)?;
        let encoded_on_device = jpeg_backend_uses_device(encoded.backend);
        if encoded_on_device {
            self.metrics.record_gpu_input();
        } else {
            self.metrics.record_cpu_input();
        }
        self.metrics.record_pixel_profile(profile);
        self.metrics
            .record_transcode_route(encoded_on_device, encoded_on_device);
        self.metrics.record_jpeg_decode_fallback();
        self.metrics
            .record_input_decode_duration(input_decode_duration);
        self.metrics.record_compose_duration(compose_duration);
        match encoded.backend {
            JpegBackend::Cpu | JpegBackend::Auto => {
                self.metrics.record_jpeg_cpu_encode(encode_duration);
            }
            JpegBackend::Metal | JpegBackend::Cuda => {}
        }
        Ok(())
    }
}
