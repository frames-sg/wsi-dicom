use std::path::Path;
use std::time::Duration;

use wsi_rs::Slide;

use super::j2k_policy::{
    effective_lossless_j2k_encode_backend, jpeg_direct_htj2k_supported_for_backend,
    lossless_j2k_cpu_fallback_indices, reject_lossy_j2k_lossless_fallback,
    validate_dicom_j2k_frame,
};
use super::lossless_j2k_cpu::{
    encode_cpu_input_lossless_j2k_planned_batch, LosslessJ2kCpuBatchOutcome,
    LosslessJ2kCpuBatchSettings,
};
use super::lossless_j2k_direct_routes::{
    encode_cpu_input_tile, encode_direct_lossless_j2k_routes, lossless_j2k_direct_route_succeeded,
    ExistingLosslessJ2kFrameContext, LosslessJ2kDirectRouteBatch,
};
use super::lossless_j2k_plan::LosslessJ2kPlannedFrame;
use super::{ensure_consistent_pixel_profile, hybrid_lane, j2k_direct_htj2k, jpeg_direct_htj2k};
use crate::coordinate::InstanceCoordinate;
use crate::encode::{DicomJ2kEncoder, EncodedDicomJ2kFrame};
use crate::error::Error;
use crate::options::{NormalizedExportOptions, TransferSyntax};
use crate::report::ExportMetrics;
use crate::routing::{j2k_encode_transfer_syntax, j2k_encoded_lossless_profile};
use crate::tile::PixelProfile;

use super::scatter_indexed_results;

#[cfg(all(feature = "metal", target_os = "macos"))]
use super::j2k_policy::{
    auto_metal_input_route_cache_key, effective_gpu_pipeline_depth,
    lossless_j2k_auto_allows_metal_input, lossless_j2k_auto_route_probe_frames,
    lossless_j2k_auto_should_start_cpu_only, lossless_j2k_metal_input_preference,
};
#[cfg(all(feature = "metal", target_os = "macos"))]
use super::metal_input::{
    finalize_auto_metal_input_probe_scope, probe_auto_metal_input_tile_run,
    try_encode_metal_input_tile_run, AutoMetalInputProbeRequest, MetalInputTileReader,
    MetalInputTileRunRequest, RoutedLosslessJ2kTile,
};
#[cfg(all(feature = "metal", target_os = "macos"))]
use super::route_cache::AutoLosslessJ2kRouteDecision;

struct ResolvedLosslessJ2kFallbackFrame {
    encoded: Result<EncodedDicomJ2kFrame, Error>,
    profile: PixelProfile,
    used_gpu_input: bool,
    input_decode_duration: Duration,
    compose_duration: Duration,
}

#[derive(Clone, Copy)]
pub(super) struct LosslessJ2kBatchContext<'a> {
    pub(super) slide: &'a Slide,
    pub(super) level: &'a wsi_rs::Level,
    pub(super) planned: &'a [LosslessJ2kPlannedFrame],
    pub(super) options: &'a NormalizedExportOptions,
    pub(super) location: InstanceCoordinate,
    pub(super) tile_size: u32,
}

pub(super) struct LosslessJ2kRoutePipeline {
    encoder: DicomJ2kEncoder,
    #[cfg(all(feature = "metal", target_os = "macos"))]
    pub(super) metal_input: MetalInputTileReader,
    pub(super) metrics: ExportMetrics,
    pub(super) pixel_profile: Option<PixelProfile>,
    jpeg_direct_encoder: Option<jpeg_direct_htj2k::BatchEncoder>,
    /// Frames the automatic route probe may examine.
    #[cfg(all(feature = "metal", target_os = "macos"))]
    auto_probe_frame_count: usize,
}

impl LosslessJ2kRoutePipeline {
    pub(super) fn new(
        _source_path: &Path,
        options: &NormalizedExportOptions,
        _location: InstanceCoordinate,
        route_scope_frames: u64,
    ) -> Result<Self, Error> {
        // An export's scope is a u32 frame count; only a route profile's can
        // exceed usize.
        #[cfg(all(feature = "metal", target_os = "macos"))]
        let auto_probe_frame_count =
            usize::try_from(route_scope_frames).map_err(|_| Error::Unsupported {
                reason: "route profile frame count exceeds platform addressable memory".into(),
            })?;
        let effective_backend = effective_lossless_j2k_encode_backend(options, route_scope_frames);
        let encoder = DicomJ2kEncoder::new(
            effective_backend,
            j2k_encode_transfer_syntax(options.semantics.transfer_syntax),
            options.execution.codec_validation,
        )
        .with_j2k_decomposition_levels(options.execution.j2k_decomposition_levels)
        .with_gpu_encode_tuning(
            options.execution.gpu.encode_inflight_tiles,
            hybrid_lane::effective_lossless_gpu_encode_memory_mib(options, route_scope_frames),
        );
        #[cfg(all(feature = "metal", target_os = "macos"))]
        let mut encoder = encoder;
        #[cfg(all(feature = "metal", target_os = "macos"))]
        let metal_input_backend = lossless_j2k_metal_input_preference(
            effective_backend,
            options.execution.source_device_decode,
        );
        #[cfg(all(feature = "metal", target_os = "macos"))]
        let mut metal_input = MetalInputTileReader::new_for_lossless_j2k(
            metal_input_backend,
            lossless_j2k_auto_allows_metal_input(
                metal_input_backend,
                options.semantics.transfer_syntax,
                route_scope_frames,
                options.execution.source_device_decode,
            ),
            auto_metal_input_route_cache_key(_source_path, *options, _location, route_scope_frames),
            options.execution.source_device_decode,
        )
        .with_row_batch_tuning(
            options.execution.gpu.row_batch_rows,
            hybrid_lane::effective_lossless_gpu_row_batch_target_tiles(options, route_scope_frames),
        )
        .with_pipeline_depth(effective_gpu_pipeline_depth(options))
        .with_frame_limit(route_scope_frames);
        #[cfg(all(feature = "metal", target_os = "macos"))]
        {
            metal_input.max_prepared_frame_bytes = options.resources.max_prepared_frame_bytes;
        }
        #[cfg(all(feature = "metal", target_os = "macos"))]
        if lossless_j2k_auto_should_start_cpu_only(
            effective_backend,
            options.semantics.transfer_syntax,
            route_scope_frames,
            options.execution.source_device_decode,
        ) || metal_input.auto_route_decision() == AutoLosslessJ2kRouteDecision::CpuOnly
        {
            encoder.force_cpu_only_for_auto();
        }
        let metrics = ExportMetrics::default();
        #[cfg(all(feature = "metal", target_os = "macos"))]
        let mut metrics = metrics;
        #[cfg(all(feature = "metal", target_os = "macos"))]
        if metal_input.enabled() {
            metrics.record_gpu_pipeline_depth(effective_gpu_pipeline_depth(options));
        }
        let jpeg_direct_encoder = jpeg_direct_htj2k_supported_for_backend(
            options.semantics.transfer_syntax,
            effective_backend,
        )
        .then(|| {
            jpeg_direct_htj2k::BatchEncoder::new(
                options.semantics.transfer_syntax,
                options.semantics.jpeg_direct_htj2k_profile,
                effective_backend,
            )
        })
        .transpose()?;

        Ok(Self {
            encoder,
            #[cfg(all(feature = "metal", target_os = "macos"))]
            metal_input,
            metrics,
            pixel_profile: None,
            jpeg_direct_encoder,
            #[cfg(all(feature = "metal", target_os = "macos"))]
            auto_probe_frame_count,
        })
    }

    /// Run a planned batch, whose first tile row is `row`, through the
    /// compressed-domain routes, then device input, then CPU encodes of the
    /// frames no earlier route produced. `direct_j2k` holds the batch's
    /// recodes from [`j2k_direct_htj2k::recode_planned_batch`], which runs
    /// first because it can revise the plan.
    pub(super) fn route_batch(
        &mut self,
        context: LosslessJ2kBatchContext<'_>,
        direct_j2k: Vec<Option<Result<j2k_direct_htj2k::BatchOutcome, Error>>>,
        _row: u64,
    ) -> Result<LosslessJ2kRoutedBatch, Error> {
        let direct_routes =
            encode_direct_lossless_j2k_routes(context, &mut self.jpeg_direct_encoder, direct_j2k)?;
        #[cfg(all(feature = "metal", target_os = "macos"))]
        let routed_tiles = route_lossless_j2k_metal_input_runs(
            context,
            &mut self.metal_input,
            &mut self.encoder,
            _row,
            &direct_routes,
            self.auto_probe_frame_count,
            &mut self.metrics,
        )?;
        let cpu_batch_results = encode_lossless_j2k_cpu_fallback_batch(
            context,
            &mut self.encoder,
            &mut self.metrics,
            |idx| {
                #[cfg(all(feature = "metal", target_os = "macos"))]
                if routed_tiles[idx].is_some() {
                    return true;
                }
                lossless_j2k_direct_route_succeeded(&direct_routes, idx)
            },
        )?;
        Ok(LosslessJ2kRoutedBatch {
            direct_routes,
            #[cfg(all(feature = "metal", target_os = "macos"))]
            routed_tiles,
            cpu_batch_results,
        })
    }

    /// Frame `idx` of a routed batch, for recording the codestream a
    /// passthrough or direct route left for it.
    pub(super) fn existing_frame<'a>(
        &'a mut self,
        context: LosslessJ2kBatchContext<'a>,
        batch: &'a mut LosslessJ2kRoutedBatch,
        idx: usize,
    ) -> ExistingLosslessJ2kFrameContext<'a> {
        ExistingLosslessJ2kFrameContext {
            idx,
            planned_frame: &context.planned[idx],
            direct_routes: &mut batch.direct_routes,
            options: context.options,
            metrics: &mut self.metrics,
            pixel_profile: &mut self.pixel_profile,
        }
    }

    /// The validated encode of frame `idx`, which no compressed-domain route
    /// produced: the batch's device or CPU result, or else a CPU encode now.
    /// `map_encode_error` adapts an encode or validation failure.
    pub(super) fn encoded_frame(
        &mut self,
        context: LosslessJ2kBatchContext<'_>,
        batch: &mut LosslessJ2kRoutedBatch,
        idx: usize,
        mismatch_reason: &'static str,
        map_encode_error: impl FnOnce(Error) -> Error,
    ) -> Result<EncodedDicomJ2kFrame, Error> {
        let planned_frame = &context.planned[idx];
        let transfer_syntax = context.options.semantics.transfer_syntax;
        reject_lossy_j2k_lossless_fallback(planned_frame, transfer_syntax)?;
        if planned_frame.compressed_source_reencode {
            self.metrics.record_compressed_source_reencode();
        }
        let resolved = resolve_lossless_j2k_fallback_frame(
            context,
            &mut self.encoder,
            planned_frame,
            &mut batch.cpu_batch_results[idx],
            #[cfg(all(feature = "metal", target_os = "macos"))]
            batch.routed_tiles[idx].take(),
        )?;
        record_resolved_lossless_j2k_fallback_frame(
            &mut self.metrics,
            &mut self.pixel_profile,
            resolved,
            transfer_syntax,
            mismatch_reason,
            map_encode_error,
        )
    }
}

/// One planned batch after every route has run, indexed like its plan.
pub(super) struct LosslessJ2kRoutedBatch {
    direct_routes: LosslessJ2kDirectRouteBatch,
    #[cfg(all(feature = "metal", target_os = "macos"))]
    routed_tiles: Vec<Option<RoutedLosslessJ2kTile>>,
    cpu_batch_results: Vec<Option<LosslessJ2kCpuBatchOutcome>>,
}

fn encode_lossless_j2k_cpu_fallback_batch(
    context: LosslessJ2kBatchContext<'_>,
    j2k_encoder: &mut DicomJ2kEncoder,
    _metrics: &mut ExportMetrics,
    mut skip_index: impl FnMut(usize) -> bool,
) -> Result<Vec<Option<LosslessJ2kCpuBatchOutcome>>, Error> {
    let LosslessJ2kBatchContext {
        slide,
        level,
        planned,
        options,
        location,
        tile_size,
    } = context;
    let mut cpu_batch_results: Vec<Option<LosslessJ2kCpuBatchOutcome>> =
        (0..planned.len()).map(|_| None).collect();
    if let Some((
        transfer_syntax,
        codec_validation,
        j2k_decomposition_levels,
        reversible_transform,
    )) = (options.semantics.transfer_syntax != TransferSyntax::Jpeg2000)
        .then(|| j2k_encoder.cpu_batch_settings())
        .flatten()
    {
        let cpu_indices =
            lossless_j2k_cpu_fallback_indices(planned, options.semantics.transfer_syntax, |idx| {
                skip_index(idx)
            });
        scatter_indexed_results(
            &mut cpu_batch_results,
            encode_cpu_input_lossless_j2k_planned_batch(
                slide,
                level,
                LosslessJ2kCpuBatchSettings {
                    transfer_syntax,
                    codec_validation,
                    j2k_decomposition_levels,
                    reversible_transform,
                    max_prepared_frame_bytes: options.resources.max_prepared_frame_bytes,
                },
                location,
                planned,
                &cpu_indices,
                tile_size,
            )?,
        )?;
    }
    #[cfg(all(feature = "metal", target_os = "macos"))]
    if options.semantics.transfer_syntax != TransferSyntax::Jpeg2000
        && j2k_encoder.cpu_batch_settings().is_none()
    {
        let indices = lossless_j2k_cpu_fallback_indices(
            planned,
            options.semantics.transfer_syntax,
            skip_index,
        );
        scatter_indexed_results(
            &mut cpu_batch_results,
            super::lossless_j2k_host::encode_host_fallback_batch(
                context,
                j2k_encoder,
                &indices,
                _metrics,
            )?,
        )?;
    }
    Ok(cpu_batch_results)
}

fn resolve_lossless_j2k_fallback_frame(
    context: LosslessJ2kBatchContext<'_>,
    j2k_encoder: &mut DicomJ2kEncoder,
    planned_frame: &LosslessJ2kPlannedFrame,
    cpu_batch_result: &mut Option<LosslessJ2kCpuBatchOutcome>,
    #[cfg(all(feature = "metal", target_os = "macos"))] routed_encoded: Option<
        RoutedLosslessJ2kTile,
    >,
) -> Result<ResolvedLosslessJ2kFallbackFrame, Error> {
    let LosslessJ2kBatchContext {
        slide,
        options,
        location,
        tile_size,
        ..
    } = context;
    let transfer_syntax = options.semantics.transfer_syntax;
    #[cfg(all(feature = "metal", target_os = "macos"))]
    if let Some(routed) = routed_encoded {
        return Ok(ResolvedLosslessJ2kFallbackFrame {
            encoded: routed.encoded,
            profile: j2k_encoded_lossless_profile(routed.profile, transfer_syntax),
            used_gpu_input: routed.used_gpu_input,
            input_decode_duration: Duration::ZERO,
            compose_duration: Duration::ZERO,
        });
    }

    let outcome = match cpu_batch_result.take() {
        Some(outcome) => outcome,
        None => encode_cpu_input_tile(
            slide,
            j2k_encoder,
            location,
            planned_frame.rect(),
            tile_size,
        )?,
    };

    Ok(ResolvedLosslessJ2kFallbackFrame {
        encoded: outcome.encoded,
        profile: j2k_encoded_lossless_profile(outcome.profile, transfer_syntax),
        used_gpu_input: false,
        input_decode_duration: outcome.input_decode_duration,
        compose_duration: outcome.compose_duration,
    })
}

fn record_resolved_lossless_j2k_fallback_frame(
    metrics: &mut ExportMetrics,
    pixel_profile: &mut Option<PixelProfile>,
    resolved: ResolvedLosslessJ2kFallbackFrame,
    transfer_syntax: TransferSyntax,
    mismatch_reason: &'static str,
    map_encode_error: impl FnOnce(Error) -> Error,
) -> Result<EncodedDicomJ2kFrame, Error> {
    if resolved.used_gpu_input {
        metrics.record_gpu_input();
    } else {
        metrics.record_cpu_input();
        metrics.record_input_decode_duration(resolved.input_decode_duration);
        metrics.record_compose_duration(resolved.compose_duration);
    }
    metrics.record_pixel_profile(resolved.profile);
    ensure_consistent_pixel_profile(pixel_profile, resolved.profile, mismatch_reason)?;

    let encoded = resolved
        .encoded
        .and_then(|mut encoded| {
            validate_dicom_j2k_frame(
                encoded.materialize_codestream()?,
                resolved.profile,
                transfer_syntax,
            )?;
            Ok(encoded)
        })
        .map_err(map_encode_error)?;
    metrics.record_encoded_frame(&encoded);
    metrics.record_transcode_route(resolved.used_gpu_input, encoded.used_device_encode);
    Ok(encoded)
}

#[cfg(all(feature = "metal", target_os = "macos"))]
fn route_lossless_j2k_metal_input_runs(
    context: LosslessJ2kBatchContext<'_>,
    metal_input: &mut MetalInputTileReader,
    j2k_encoder: &mut DicomJ2kEncoder,
    row: u64,
    direct_routes: &LosslessJ2kDirectRouteBatch,
    auto_probe_frame_count: usize,
    metrics: &mut ExportMetrics,
) -> Result<Vec<Option<RoutedLosslessJ2kTile>>, Error> {
    let LosslessJ2kBatchContext {
        slide,
        level,
        planned,
        options,
        location,
        tile_size,
    } = context;
    let transfer_syntax = options.semantics.transfer_syntax;
    let (matrix_columns, matrix_rows) = level.dimensions;
    let tiles_across = matrix_columns.div_ceil(u64::from(tile_size));
    let mut routed_tiles: Vec<Option<RoutedLosslessJ2kTile>> =
        (0..planned.len()).map(|_| None).collect();
    let mut run_start = 0usize;
    while run_start < planned.len() {
        if planned[run_start].passthrough.is_some()
            || lossless_j2k_direct_route_succeeded(direct_routes, run_start)
        {
            run_start += 1;
            continue;
        }
        let mut run_end = run_start + 1;
        while run_end < planned.len()
            && planned[run_end].passthrough.is_none()
            && !lossless_j2k_direct_route_succeeded(direct_routes, run_end)
            && planned[run_end].directly_follows(&planned[run_end - 1])
        {
            run_end += 1;
        }
        if transfer_syntax.is_jpeg2000_passthrough_only() {
            run_start = run_end;
            continue;
        }
        if metal_input.auto_input_probe_pending() {
            let probe_start_frame = row
                .checked_mul(tiles_across)
                .and_then(|start| start.checked_add(planned[run_start].col))
                .and_then(|index| usize::try_from(index).ok())
                .ok_or_else(|| Error::Unsupported {
                    reason: "auto route probe start frame exceeds usize".into(),
                })?;
            let probe_target = lossless_j2k_auto_route_probe_frames(rayon::current_num_threads())
                .min(auto_probe_frame_count.saturating_sub(probe_start_frame));
            let probe_frames = metal_input.auto_input_probe_remaining_frames(probe_target);
            let probe_end = (run_start + probe_frames).min(run_end);
            let probe_run = probe_auto_metal_input_tile_run(
                slide,
                metal_input,
                j2k_encoder,
                AutoMetalInputProbeRequest {
                    level,
                    location,
                    row,
                    planned: &planned[run_start..probe_end],
                    probe_start_frame,
                    route_scope_frames: auto_probe_frame_count,
                    matrix_columns,
                    matrix_rows,
                    tile_size,
                },
            )?;
            let selected_gpu_input =
                probe_run.route == AutoLosslessJ2kRouteDecision::GpuInputDeviceEncode;
            if selected_gpu_input {
                metrics.record_gpu_input_decode_duration(probe_run.input_decode_duration);
                metrics.record_gpu_compose_duration(probe_run.compose_duration);
            } else {
                metrics.record_input_decode_duration(probe_run.input_decode_duration);
                metrics.record_compose_duration(probe_run.compose_duration);
            }
            metrics.record_gpu_batches(
                probe_run.gpu_input_decode_batches,
                probe_run.gpu_compose_batches,
                probe_run.gpu_encode_batches,
            );
            metrics.record_gpu_encode_batch_stats(probe_run.gpu_encode_stats);
            metrics.record_auto_route_probe(
                u64::try_from(probe_end - run_start).map_err(|_| Error::Unsupported {
                    reason: "auto route probe frame count exceeds u64".into(),
                })?,
                probe_run.probe_cpu_duration,
                probe_run.probe_gpu_duration,
                probe_run.probe_gpu_batches,
                selected_gpu_input,
            );
            for (slot, encoded) in routed_tiles[run_start..probe_end]
                .iter_mut()
                .zip(probe_run.tiles)
            {
                *slot = encoded;
            }
            run_start = probe_end;
            continue;
        }
        if metal_input.enabled() {
            let metal_run = try_encode_metal_input_tile_run(
                slide,
                metal_input,
                j2k_encoder,
                MetalInputTileRunRequest {
                    level,
                    location,
                    row,
                    start_col: planned[run_start].col,
                    tile_count: run_end - run_start,
                    matrix_columns,
                    matrix_rows,
                    tile_size,
                },
            )?;
            if metal_run.used_gpu_input {
                metrics.record_gpu_input_decode_duration(metal_run.input_decode_duration);
                metrics.record_gpu_compose_duration(metal_run.compose_duration);
            } else {
                metrics.record_input_decode_duration(metal_run.input_decode_duration);
                metrics.record_compose_duration(metal_run.compose_duration);
            }
            metrics.record_gpu_batches(
                metal_run.input_decode_batches,
                metal_run.compose_batches,
                metal_run.encode_batches,
            );
            metrics.record_gpu_encode_batch_stats(metal_run.gpu_encode_stats);
            metrics.record_gpu_row_batch_config(
                metal_run.row_batch_rows,
                metal_run.row_batch_target_tiles,
            );
            for (slot, encoded) in routed_tiles[run_start..run_end]
                .iter_mut()
                .zip(metal_run.tiles)
            {
                *slot = encoded.map(|(encoded, profile)| RoutedLosslessJ2kTile {
                    encoded: Ok(encoded),
                    profile,
                    used_gpu_input: metal_run.used_gpu_input,
                });
            }
        }
        run_start = run_end;
    }
    if metal_input.auto_input_probe_pending() {
        if let Some(last) = planned.last() {
            let examined_frames = last
                .row
                .checked_mul(tiles_across)
                .and_then(|start| start.checked_add(last.col))
                .and_then(|index| index.checked_add(1))
                .and_then(|count| usize::try_from(count).ok())
                .unwrap_or(usize::MAX);
            finalize_auto_metal_input_probe_scope(metal_input, j2k_encoder, examined_frames);
        }
    }
    Ok(routed_tiles)
}
