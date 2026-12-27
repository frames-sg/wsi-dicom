use std::path::Path;

use wsi_rs::Slide;

use super::super::ensure_consistent_pixel_profile;
use super::super::j2k_direct_htj2k;
use super::super::jpeg_baseline::{
    jpeg_baseline_route_frame_geometry, raw_rgb_passthrough_has_no_geometry_fallback,
    JpegBaselineFrameLocation, JpegBaselinePlannedFrame,
};
use super::super::jpeg_baseline_frames::{
    JpegFrameRouter, JpegFrameSink, JpegProfileMismatchReasons,
};
use super::super::jpeg_baseline_pipeline::{
    plan_jpeg_baseline_row, record_compressed_source_reencodes, record_jpeg_retile_rejections,
    JpegBaselineRowPlanRequest,
};
use super::super::lossless_j2k_direct_routes::try_profile_existing_lossless_j2k_frame;
use super::super::lossless_j2k_pipeline::{LosslessJ2kBatchContext, LosslessJ2kRoutePipeline};
use super::super::lossless_j2k_plan::{
    plan_lossless_j2k_frames_with_preflight, LosslessJ2kPlanRequest, WholeLevelJpegPreflight,
};
use super::super::route_plan::{
    incompatible_frame_route, PlannedFrameRoute, RouteExecutionContext,
};
use super::super::tile_grid::TileGrid;
use super::{check_route_level_deadline, RouteLevelDeadline};
use crate::error::Error;
use crate::options::NormalizedExportOptions;
use crate::report::ExportMetrics;
use crate::routing::j2k_family_passthrough_probe_allowed;

pub(super) fn profile_lossless_j2k_routes(
    slide: &Slide,
    source_path: &Path,
    options: NormalizedExportOptions,
    level: &wsi_rs::Level,
    location: JpegBaselineFrameLocation,
    max_frames: u64,
    deadline: Option<RouteLevelDeadline>,
) -> Result<ExportMetrics, Error> {
    let level_idx = location.level_idx;
    let grid = TileGrid::for_level(&options, level)?;
    let tile_size = grid.tile_size;
    let route_scope_frames = grid.frame_count_u64()?.min(max_frames);
    let mut pipeline =
        LosslessJ2kRoutePipeline::new(source_path, &options, location, route_scope_frames)?;
    let mut remaining = max_frames;
    let allow_passthrough_probe =
        j2k_family_passthrough_probe_allowed(source_path, options.semantics.transfer_syntax);
    let route_context = RouteExecutionContext::new(
        options.semantics.transfer_syntax,
        options.execution.encode_backend,
    );
    let jpeg_preflight = WholeLevelJpegPreflight::profile(level, options.semantics.transfer_syntax);

    for row in 0..grid.tiles_down {
        if remaining == 0 {
            break;
        }
        check_route_level_deadline(deadline, level_idx)?;
        let row_tile_count = grid.row_tile_count(row)?.min(remaining);
        let mut planned = plan_lossless_j2k_frames_with_preflight(
            slide,
            LosslessJ2kPlanRequest {
                location,
                start_row: row,
                row_count: 1,
                start_col: 0,
                tile_count: row_tile_count,
                grid: grid.frame_grid(),
                transfer_syntax: options.semantics.transfer_syntax,
                allow_passthrough_probe,
                pixel_reencode: options.semantics.pixel_reencode,
            },
            jpeg_preflight,
            None,
        )?;
        let direct_j2k = j2k_direct_htj2k::recode_planned_batch(&mut planned, &options)?;
        let batch_context = LosslessJ2kBatchContext {
            slide,
            level,
            planned: &planned,
            options: &options,
            location,
            tile_size,
        };
        let mut batch = pipeline.route_batch(batch_context, direct_j2k, row)?;
        for (idx, planned_frame) in planned.iter().enumerate() {
            let decision = planned_frame.route_decision(route_context);
            if try_profile_existing_lossless_j2k_frame(pipeline.existing_frame(
                batch_context,
                &mut batch,
                idx,
            ))? {
                remaining = remaining.saturating_sub(1);
                continue;
            }
            if !decision.allows_j2k_encode() {
                pipeline
                    .metrics
                    .record_j2k_passthrough_only_fallback_classification();
                remaining = remaining.saturating_sub(1);
                continue;
            }
            let encoded = pipeline.encoded_frame(
                batch_context,
                &mut batch,
                idx,
                "pixel profile changed across profiled frames",
                |err| err,
            )?;
            let _ = encoded.codestream_bytes()?;
            remaining = remaining.saturating_sub(1);
        }
    }

    Ok(pipeline.metrics)
}

/// Route profiling encodes like an export but keeps no frame.
struct ProfiledJpegFrames;

impl JpegFrameSink for ProfiledJpegFrames {
    const PROFILE_CHANGED: JpegProfileMismatchReasons = JpegProfileMismatchReasons {
        passthrough: "JPEG passthrough pixel profile changed across profiled frames",
        retile: "JPEG retile pixel profile changed across profiled frames",
        blank: "blank JPEG Baseline pixel profile changed across profiled frames",
        encoded: "JPEG Baseline pixel profile changed across profiled frames",
    };
}

pub(super) fn profile_jpeg_baseline_routes(
    slide: &Slide,
    normalized_options: NormalizedExportOptions,
    level: &wsi_rs::Level,
    location: JpegBaselineFrameLocation,
    max_frames: u64,
) -> Result<ExportMetrics, Error> {
    let geometry = jpeg_baseline_route_frame_geometry(
        slide,
        level,
        location,
        normalized_options.semantics.tile_size,
    )?;
    let mut router = JpegFrameRouter::new(
        slide,
        &normalized_options,
        level,
        location,
        geometry,
        None,
        ProfiledJpegFrames,
    );
    for row in 0..geometry.tiles_down {
        // Every routed frame is counted exactly once in the route totals.
        let remaining = max_frames.saturating_sub(router.metrics.routes.total_frames);
        if remaining == 0 {
            break;
        }
        router.route_row(row, geometry.tiles_across.min(remaining))?;
    }

    Ok(router.metrics)
}

pub(super) fn coverage_jpeg_baseline_routes(
    slide: &Slide,
    normalized_options: NormalizedExportOptions,
    level: &wsi_rs::Level,
    location: JpegBaselineFrameLocation,
    max_frames: u64,
    deadline: Option<RouteLevelDeadline>,
) -> Result<ExportMetrics, Error> {
    let level_idx = location.level_idx;
    let geometry = jpeg_baseline_route_frame_geometry(
        slide,
        level,
        location,
        normalized_options.semantics.tile_size,
    )?;
    let (tiles_across, tiles_down) = (geometry.tiles_across, geometry.tiles_down);
    let allow_raw_rgb_passthrough =
        raw_rgb_passthrough_has_no_geometry_fallback(slide, level, location, geometry);
    let mut metrics = ExportMetrics::default();
    let mut pixel_profile = None;
    let mut remaining = max_frames;
    let route_context = RouteExecutionContext::new(
        normalized_options.semantics.transfer_syntax,
        normalized_options.execution.encode_backend,
    );

    for row in 0..tiles_down {
        if remaining == 0 {
            break;
        }
        check_route_level_deadline(deadline, level_idx)?;
        let row_tile_count = tiles_across.min(remaining);
        let row_plan = plan_jpeg_baseline_row(
            slide,
            JpegBaselineRowPlanRequest {
                level,
                per_frame_plan: None,
                location,
                row,
                tile_count: row_tile_count,
                grid: geometry.frame_grid(),
                allow_raw_rgb_passthrough,
                pixel_reencode: normalized_options.semantics.pixel_reencode,
            },
        )?;
        record_jpeg_retile_rejections(&mut metrics, &row_plan.retile_rejections);
        for planned_frame in &row_plan.frames {
            let decision = planned_frame.route_decision(route_context);
            match (decision.route, planned_frame) {
                (
                    PlannedFrameRoute::JpegPassthrough,
                    JpegBaselinePlannedFrame::Passthrough { profile, .. },
                ) => {
                    ensure_consistent_pixel_profile(
                        &mut pixel_profile,
                        *profile,
                        "JPEG passthrough pixel profile changed across coverage frames",
                    )?;
                    metrics.record_passthrough_frame();
                    metrics.record_pixel_profile(*profile);
                }
                (
                    PlannedFrameRoute::JpegRetile,
                    JpegBaselinePlannedFrame::Retile {
                        profile,
                        retile_duration,
                        ..
                    },
                ) => {
                    ensure_consistent_pixel_profile(
                        &mut pixel_profile,
                        *profile,
                        "JPEG retile pixel profile changed across coverage frames",
                    )?;
                    metrics.record_jpeg_retile_baseline_frame(*retile_duration);
                    metrics.record_pixel_profile(*profile);
                }
                (PlannedFrameRoute::Blank, JpegBaselinePlannedFrame::Blank { profile, .. }) => {
                    ensure_consistent_pixel_profile(
                        &mut pixel_profile,
                        *profile,
                        "blank JPEG Baseline pixel profile changed across coverage frames",
                    )?;
                    metrics.record_cpu_input();
                    metrics.record_pixel_profile(*profile);
                    metrics.record_transcode_route(false, false);
                    metrics.record_jpeg_decode_fallback();
                }
                (
                    PlannedFrameRoute::JpegCpuEncode | PlannedFrameRoute::JpegDeviceEncodeCandidate,
                    JpegBaselinePlannedFrame::Fallback { .. },
                ) => {
                    record_compressed_source_reencodes(
                        &mut metrics,
                        std::slice::from_ref(planned_frame),
                    );
                    metrics.record_jpeg_cpu_fallback_route_classification();
                }
                (route, _) => return Err(incompatible_frame_route("JPEG", route)),
            }
            remaining = remaining.saturating_sub(1);
        }
    }

    Ok(metrics)
}
