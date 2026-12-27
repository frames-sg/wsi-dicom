use std::time::Instant;

use wsi_rs::Slide;

use super::frame_region::decoded_frame_bytes;
use super::j2k_direct_htj2k;
use super::j2k_policy::lossless_j2k_cpu_row_batch_count;
use super::lossless_j2k_direct_routes::try_write_existing_lossless_j2k_frame;
use super::lossless_j2k_pipeline::{LosslessJ2kBatchContext, LosslessJ2kRoutePipeline};
use super::lossless_j2k_plan::{
    plan_lossless_j2k_frames_with_preflight, LosslessJ2kPlanRequest, LosslessJ2kPlannedFrame,
    WholeLevelJpegPreflight,
};
use super::pending_instance::{InstanceSpool, PendingLosslessInstance};
use super::route_plan::RouteExecutionContext;
use super::tile_grid::TileGrid;
use super::InstanceExportContext;
use crate::error::Error;
use crate::lossy::{LossyCompressionAccumulator, HTJ2K_METHOD};
use crate::options::TransferSyntax;
use crate::request::ExportRequest;
use crate::routing::{j2k_family_passthrough_probe_allowed, unsupported_j2k_route_error};
use crate::tile::PixelProfile;
use crate::writer::PixelDataSink;

#[cfg(all(feature = "metal", target_os = "macos"))]
use super::metal_input::MetalInputTileReader;

/// A row batch planned on a scoped thread ahead of its use.
struct PrefetchedPlan<'scope> {
    request: LosslessJ2kPlanRequest,
    handle: std::thread::ScopedJoinHandle<'scope, Result<Vec<LosslessJ2kPlannedFrame>, Error>>,
}

impl PrefetchedPlan<'_> {
    fn join(self) -> Result<Vec<LosslessJ2kPlannedFrame>, Error> {
        self.handle.join().map_err(|_| Error::Encode {
            message: "lossless J2K frame planning thread panicked".into(),
        })?
    }
}

fn row_batch_count(
    #[cfg(all(feature = "metal", target_os = "macos"))] metal_input: &MetalInputTileReader,
    tiles_across: u64,
    remaining_rows: u64,
) -> u64 {
    #[cfg(all(feature = "metal", target_os = "macos"))]
    if metal_input.enabled() || metal_input.auto_input_probe_pending() {
        // Device input keeps its own multi-row lookahead keyed by single rows.
        return 1;
    }
    lossless_j2k_cpu_row_batch_count(tiles_across, remaining_rows)
}

fn row_batch_shape_settled(
    #[cfg(all(feature = "metal", target_os = "macos"))] metal_input: &MetalInputTileReader,
) -> bool {
    #[cfg(all(feature = "metal", target_os = "macos"))]
    if metal_input.auto_input_probe_pending() {
        return false;
    }
    true
}

/// Decoded size of one frame this export encoded as HTJ2K, for its lossy
/// compression ratio.
fn htj2k_frame_decoded_bytes(
    pixel_profile: Option<PixelProfile>,
    tile_size: u32,
) -> Result<u64, Error> {
    let profile = pixel_profile.ok_or_else(|| Error::Metadata {
        reason: "encoded HTJ2K frame did not establish a pixel profile".into(),
    })?;
    decoded_frame_bytes(tile_size, tile_size, profile)
}

pub(super) fn prepare_lossless_j2k_instance<'a>(
    slide: &Slide,
    request: &ExportRequest,
    export: InstanceExportContext<'a>,
) -> Result<PendingLosslessInstance<'a>, Error> {
    let InstanceExportContext {
        options,
        coordinate,
        level,
        per_frame_plan,
        ..
    } = export;
    let mut spool = InstanceSpool::begin(slide, request, export)?;
    let TileGrid {
        tile_size,
        tiles_across,
        tiles_down,
        ..
    } = spool.grid;
    let frame_grid = spool.output.frame_grid;
    let dense_frame_count = spool.grid.frame_count_u32()?;
    let location = coordinate;
    let mut pipeline = LosslessJ2kRoutePipeline::new(
        &request.source_path,
        options,
        location,
        u64::from(dense_frame_count),
    )?;
    #[cfg(all(feature = "metal", target_os = "macos"))]
    {
        pipeline.metal_input.sparse_frames = per_frame_plan.is_some_and(|plan| plan.is_sparse());
    }
    let mut source_lossy_compression = LossyCompressionAccumulator::default();
    let mut target_lossy_compression = LossyCompressionAccumulator::default();
    let jpeg_preflight = WholeLevelJpegPreflight::profile(level, options.semantics.transfer_syntax);
    let allow_passthrough_probe = j2k_family_passthrough_probe_allowed(
        &request.source_path,
        options.semantics.transfer_syntax,
    );
    let route_context = RouteExecutionContext::new(
        options.semantics.transfer_syntax,
        options.execution.encode_backend,
    );

    let plan_request = |start_row, row_count| LosslessJ2kPlanRequest {
        location: coordinate,
        start_row,
        row_count,
        start_col: 0,
        tile_count: tiles_across,
        grid: frame_grid,
        transfer_syntax: options.semantics.transfer_syntax,
        allow_passthrough_probe,
        pixel_reencode: options.semantics.pixel_reencode,
    };

    let mut row = 0;
    std::thread::scope(|scope| -> Result<(), Error> {
        let mut prefetched: Option<PrefetchedPlan<'_>> = None;
        while row < tiles_down {
            let planned_row_count = row_batch_count(
                #[cfg(all(feature = "metal", target_os = "macos"))]
                &pipeline.metal_input,
                tiles_across,
                tiles_down - row,
            );
            let mut planned = match prefetched.take() {
                Some(plan)
                    if plan.request.start_row == row
                        && plan.request.row_count == planned_row_count =>
                {
                    plan.join()?
                }
                stale => {
                    if let Some(plan) = stale {
                        // The route changed the batch shape; the stale plan is unused.
                        let _ = plan.join();
                    }
                    plan_lossless_j2k_frames_with_preflight(
                        slide,
                        plan_request(row, planned_row_count),
                        jpeg_preflight,
                        per_frame_plan,
                    )?
                }
            };
            // Plan the next batch (raw reads and JPEG retile probes) while this one
            // encodes and writes. The batch shape is fixed once any auto probe ends.
            let next_row = row.saturating_add(planned_row_count);
            if next_row < tiles_down
                && row_batch_shape_settled(
                    #[cfg(all(feature = "metal", target_os = "macos"))]
                    &pipeline.metal_input,
                )
            {
                let next_count = row_batch_count(
                    #[cfg(all(feature = "metal", target_os = "macos"))]
                    &pipeline.metal_input,
                    tiles_across,
                    tiles_down - next_row,
                );
                let request = plan_request(next_row, next_count);
                prefetched = Some(PrefetchedPlan {
                    request,
                    handle: scope.spawn(move || {
                        plan_lossless_j2k_frames_with_preflight(
                            slide,
                            request,
                            jpeg_preflight,
                            per_frame_plan,
                        )
                    }),
                });
            }
            for source in planned
                .iter()
                .filter_map(|frame| frame.source_lossy_compression.as_ref())
            {
                source_lossy_compression.observe(source)?;
            }
            let direct_j2k = j2k_direct_htj2k::recode_planned_batch(&mut planned, options)?;
            let batch_context = LosslessJ2kBatchContext {
                slide,
                level,
                planned: &planned,
                options,
                location,
                tile_size,
            };
            let mut batch = pipeline.route_batch(batch_context, direct_j2k, row)?;
            for (idx, planned_frame) in planned.iter().enumerate() {
                let decision = planned_frame.route_decision(route_context);
                let compressed_bytes_before = spool.pixel_data.total_raw_bytes();
                if try_write_existing_lossless_j2k_frame(
                    pipeline.existing_frame(batch_context, &mut batch, idx),
                    &mut spool.pixel_data,
                )? {
                    if options.semantics.transfer_syntax == TransferSyntax::Htj2k
                        && planned_frame.passthrough.is_none()
                    {
                        let compressed_bytes = spool
                            .pixel_data
                            .total_raw_bytes()
                            .checked_sub(compressed_bytes_before)
                            .ok_or_else(|| Error::Metadata {
                                reason: "encoded HTJ2K byte count decreased unexpectedly".into(),
                            })?;
                        target_lossy_compression.observe_bytes(
                            HTJ2K_METHOD,
                            htj2k_frame_decoded_bytes(pipeline.pixel_profile, tile_size)?,
                            compressed_bytes,
                        )?;
                    }
                    continue;
                }
                if !decision.allows_j2k_encode() {
                    return Err(unsupported_j2k_route_error(
                        options.semantics.transfer_syntax,
                        planned_frame.row,
                        planned_frame.col,
                    ));
                }
                let encoded = pipeline.encoded_frame(
                    batch_context,
                    &mut batch,
                    idx,
                    "pixel profile changed across frames",
                    |err| match err {
                        Error::Encode { message } => Error::FrameEncode {
                            level: coordinate.level_idx,
                            row: planned_frame.row,
                            col: planned_frame.col,
                            message,
                        },
                        other => other,
                    },
                )?;
                let codestream = encoded.into_codestream()?;
                if options.semantics.transfer_syntax == TransferSyntax::Htj2k {
                    target_lossy_compression.observe_encoded_frame(
                        HTJ2K_METHOD,
                        htj2k_frame_decoded_bytes(pipeline.pixel_profile, tile_size)?,
                        &codestream,
                    )?;
                }
                let byte_started = Instant::now();
                spool.pixel_data.push_owned_frame(codestream)?;
                pipeline
                    .metrics
                    .record_write_duration(byte_started.elapsed());
            }
            row = row
                .checked_add(planned_row_count)
                .ok_or_else(|| Error::Unsupported {
                    reason: "lossless J2K row batch overflow".into(),
                })?;
        }
        Ok(())
    })?;

    spool.finish(
        slide,
        request,
        pipeline.pixel_profile,
        source_lossy_compression,
        target_lossy_compression,
        pipeline.metrics,
    )
}
