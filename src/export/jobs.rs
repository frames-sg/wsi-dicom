use std::collections::HashSet;
use std::path::PathBuf;

use rayon::prelude::*;
use wsi_rs::Slide;

use super::frame_region::{FrameRectOverflowReasons, OutputFrameRect};
use super::jpeg_baseline::jpeg_baseline_route_frame_geometry;
use super::jpeg_baseline_instance::export_jpeg_passthrough_instance;
use super::jpeg_lossless_instance::prepare_jpeg_lossless_instance;
use super::lossless_j2k_instance::prepare_lossless_j2k_instance;
use super::pending_instance::PendingLosslessInstance;
use super::tile_grid::{checked_frame_count_u32, TileGrid};
use super::{level_pixel_spacing_mm, require_pixel_spacing_mm, InstanceExportContext};
use crate::coordinate::InstanceCoordinate;
use crate::error::{allocation_error, Error};
use crate::metadata::DicomMetadata;
use crate::options::{ConformanceLevel, NormalizedExportOptions, TransferSyntax};
use crate::report::InstanceReport;
use crate::request::ExportRequest;
use crate::tile::optical_path_groups;
use crate::uid::DicomExportIdentity;
use crate::writer::{
    extended_offset_table_metadata_bytes, FrameGrid, PerFrameFunctionalGroupsPlan,
};

#[cfg(all(feature = "metal", target_os = "macos"))]
use super::hybrid_lane;

const WSI_DICOM_EXPORT_INSTANCE_WORKERS_ENV: &str = "WSI_DICOM_EXPORT_INSTANCE_WORKERS";

#[derive(Clone)]
pub(super) struct DicomExportInstanceJob<'a> {
    pub(super) ordinal: usize,
    pub(super) instance_number: u32,
    pub(super) coordinate: InstanceCoordinate,
    pub(super) level: &'a wsi_rs::Level,
    pub(super) per_frame_plan: Option<PerFrameFunctionalGroupsPlan>,
}

#[derive(Clone, Copy)]
pub(super) struct DicomRouteProfileJob<'a> {
    pub(super) coordinate: InstanceCoordinate,
    pub(super) level: &'a wsi_rs::Level,
}

/// Messages for the two ways planning a slide's planes can fail.
struct PlanePlanReasons {
    level_index_overflow: &'static str,
    out_of_memory: &'static str,
}

/// One job per exportable plane, in instance order: scene, series, level,
/// then z, t and optical path group. `level_filter` keeps one level index and
/// `max_levels` the first levels of each series. `plan_job` receives each
/// plane's ordinal.
fn plan_level_planes<'a, T>(
    slide: &'a Slide,
    level_filter: Option<u32>,
    max_levels: Option<usize>,
    reasons: PlanePlanReasons,
    mut plan_job: impl FnMut(usize, InstanceCoordinate, &'a wsi_rs::Level) -> Result<T, Error>,
) -> Result<Vec<T>, Error> {
    let mut jobs = Vec::new();
    for (scene_idx, scene) in slide.dataset().scenes.iter().enumerate() {
        for (series_idx, series) in scene.series.iter().enumerate() {
            let level_limit = max_levels.unwrap_or(series.levels.len());
            for (level_idx, level) in series.levels.iter().take(level_limit).enumerate() {
                let level_idx = u32::try_from(level_idx).map_err(|_| Error::Unsupported {
                    reason: reasons.level_index_overflow.into(),
                })?;
                if level_filter.is_some_and(|requested_level| requested_level != level_idx) {
                    continue;
                }
                for z in 0..series.axes.z {
                    for t in 0..series.axes.t {
                        for c in optical_path_groups(series.axes.c) {
                            let coordinate =
                                InstanceCoordinate::new(scene_idx, series_idx, level_idx, z, c, t);
                            let job = plan_job(jobs.len(), coordinate, level)?;
                            jobs.try_reserve(1)
                                .map_err(allocation_error(reasons.out_of_memory))?;
                            jobs.push(job);
                        }
                    }
                }
            }
        }
    }
    Ok(jobs)
}

pub(super) fn dicom_export_instance_jobs<'a>(
    slide: &'a Slide,
    request: &ExportRequest,
) -> Result<Vec<DicomExportInstanceJob<'a>>, Error> {
    plan_level_planes(
        slide,
        request.level_filter,
        None,
        PlanePlanReasons {
            level_index_overflow: "export level index exceeds u32",
            out_of_memory: "DICOM instance plan exceeds available memory",
        },
        |ordinal, coordinate, level| {
            let instance_number = ordinal
                .checked_add(1)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| Error::Unsupported {
                    reason: "DICOM instance count exceeds u32".into(),
                })?;
            Ok(DicomExportInstanceJob {
                ordinal,
                instance_number,
                coordinate,
                level,
                per_frame_plan: None,
            })
        },
    )
}

pub(super) fn dicom_route_profile_jobs(
    slide: &Slide,
    level_filter: Option<u32>,
    max_levels: Option<u32>,
) -> Result<Vec<DicomRouteProfileJob<'_>>, Error> {
    let max_levels =
        max_levels
            .map(usize::try_from)
            .transpose()
            .map_err(|_| Error::Unsupported {
                reason: "route profiling max_levels exceeds platform addressable memory".into(),
            })?;
    plan_level_planes(
        slide,
        level_filter,
        max_levels,
        PlanePlanReasons {
            level_index_overflow: "route profiling level index exceeds u32",
            out_of_memory: "route profile job plan exceeds available memory",
        },
        |_, coordinate, level| Ok(DicomRouteProfileJob { coordinate, level }),
    )
}

pub(super) fn preflight_output_paths(
    request: &ExportRequest,
    options: &NormalizedExportOptions,
    jobs: &[DicomExportInstanceJob<'_>],
) -> Result<(), Error> {
    let mut paths = HashSet::new();
    paths.try_reserve(jobs.len()).map_err(allocation_error(
        "DICOM output path preflight exceeds available memory",
    ))?;
    for job in jobs {
        let path = job.coordinate.output_path(&request.output_dir);
        if !paths.insert(path.clone()) {
            return Err(Error::InvalidOptions {
                reason: format!("multiple export instances would write {}", path.display()),
            });
        }
        refuse_existing_output(path, options.semantics.overwrite)?;
    }
    Ok(())
}

pub(super) fn refuse_existing_output(path: PathBuf, overwrite: bool) -> Result<(), Error> {
    if !overwrite && path.exists() {
        return Err(Error::Io {
            path,
            source: std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "output file exists; enable overwrite to replace it",
            ),
        });
    }
    Ok(())
}

pub(super) fn preflight_metadata_budgets(
    slide: &Slide,
    options: &NormalizedExportOptions,
    jobs: &mut [DicomExportInstanceJob<'_>],
) -> Result<(), Error> {
    let mut total = 0u64;
    for job in jobs {
        let (frame_count, frame_grid) = metadata_frame_plan(slide, options, job)?;
        let (row_spacing_mm, column_spacing_mm) = require_pixel_spacing_mm(
            level_pixel_spacing_mm(slide, job.level, options.semantics.source_pixel_spacing_mm)?,
        )?;
        let plan = PerFrameFunctionalGroupsPlan::new(
            frame_count,
            frame_grid,
            row_spacing_mm,
            column_spacing_mm,
        )?;
        // TILED_SPARSE and explicit frame positions are optional encodings;
        // Required pads absent frames and leaves positions implicit.
        let plan = match options.semantics.conformance {
            ConformanceLevel::Optional => {
                match sparse_frame_indices(slide, job, frame_count, frame_grid)? {
                    Some(indices) => plan.with_frame_indices(indices)?,
                    None => plan,
                }
            }
            ConformanceLevel::Required => plan.without_items(),
        };
        let frame_count = plan.frame_count();
        let offset_table_bytes = extended_offset_table_metadata_bytes(frame_count)?;
        let instance_per_frame_budget = options
            .resources
            .max_instance_metadata_bytes
            .checked_sub(offset_table_bytes)
            .ok_or_else(|| Error::InvalidOptions {
                reason: format!(
                    "instance {} extended offset tables exceed max_instance_metadata_bytes={}",
                    job.instance_number, options.resources.max_instance_metadata_bytes
                ),
            })?;
        let total_per_frame_budget = options
            .resources
            .max_total_metadata_bytes
            .checked_sub(total)
            .and_then(|remaining| remaining.checked_sub(offset_table_bytes))
            .ok_or_else(|| Error::InvalidOptions {
                reason: format!(
                    "instance {} extended offset tables exceed the remaining max_total_metadata_bytes={}",
                    job.instance_number, options.resources.max_total_metadata_bytes
                ),
            })?;
        let (per_frame_budget, budget_name, budget_value) =
            if instance_per_frame_budget <= total_per_frame_budget {
                (
                    instance_per_frame_budget,
                    "max_instance_metadata_bytes",
                    options.resources.max_instance_metadata_bytes,
                )
            } else {
                (
                    total_per_frame_budget,
                    "max_total_metadata_bytes",
                    options.resources.max_total_metadata_bytes,
                )
            };
        let plan = match plan.preflight(per_frame_budget) {
            Ok(plan) => plan,
            Err(Error::InvalidOptions { reason }) => {
                return Err(Error::InvalidOptions {
                    reason: format!(
                        "instance {} metadata exceeds {budget_name}={budget_value}: {reason}",
                        job.instance_number
                    ),
                });
            }
            Err(error) => return Err(error),
        };
        let per_frame_bytes = plan.encoded_len_with_limit(per_frame_budget)?;
        job.per_frame_plan = Some(plan);
        let estimate = per_frame_bytes
            .checked_add(offset_table_bytes)
            .ok_or_else(|| Error::InvalidOptions {
                reason: "DICOM instance metadata estimate overflow".into(),
            })?;
        total = total
            .checked_add(estimate)
            .ok_or_else(|| Error::InvalidOptions {
                reason: "total DICOM metadata estimate overflow".into(),
            })?;
        if total > options.resources.max_total_metadata_bytes {
            return Err(Error::InvalidOptions {
                reason: format!(
                    "total metadata estimate of at least {total} bytes exceeds max_total_metadata_bytes={}",
                    options.resources.max_total_metadata_bytes
                ),
            });
        }
    }
    Ok(())
}

/// Grid indices of the frames that cover a present source tile, or `None`
/// when every frame does or the reader does not report tile presence. An
/// instance whose tiles are all absent also stays TILED_FULL, because a
/// TILED_SPARSE instance needs at least one frame.
fn sparse_frame_indices(
    slide: &Slide,
    job: &DicomExportInstanceJob<'_>,
    frame_count: u32,
    grid: FrameGrid,
) -> Result<Option<Vec<u32>>, Error> {
    let across = grid.frames_across();
    // Present frames, recorded once the first absent frame is found.
    let mut present: Option<Vec<u32>> = None;
    for index in 0..frame_count {
        let rect = OutputFrameRect::clamped(
            u64::from(index) % across,
            u64::from(index) / across,
            grid,
            FrameRectOverflowReasons {
                x: "source frame column position overflow",
                y: "source frame row position overflow",
            },
        )?;
        match (frame_has_source_tile(slide, job, rect)?, present.as_mut()) {
            (None, _) => return Ok(None),
            (Some(true), Some(present)) => present.push(index),
            (Some(true), None) => {}
            (Some(false), Some(_)) => {}
            (Some(false), None) => {
                let mut found = Vec::new();
                found
                    .try_reserve_exact(frame_count as usize)
                    .map_err(allocation_error(
                        "sparse frame positions exceed available memory",
                    ))?;
                found.extend(0..index);
                present = Some(found);
            }
        }
    }
    Ok(present.filter(|present| !present.is_empty()))
}

/// Whether a source tile covers the frame, or `None` when the reader does
/// not report tile presence.
fn frame_has_source_tile(
    slide: &Slide,
    job: &DicomExportInstanceJob<'_>,
    rect: OutputFrameRect,
) -> Result<Option<bool>, Error> {
    let (Ok(x), Ok(y)) = (i64::try_from(rect.x), i64::try_from(rect.y)) else {
        return Err(Error::Unsupported {
            reason: "source frame position exceeds i64".into(),
        });
    };
    for hit in job
        .level
        .tile_layout
        .tiles_for_region(x, y, rect.width, rect.height)
    {
        let present = slide
            .tile_is_present(&job.coordinate.tile_request(hit.col, hit.row))
            .map_err(|source| Error::SlideRead {
                message: source.to_string(),
            })?;
        match present {
            Some(false) => {}
            Some(true) => return Ok(Some(true)),
            None => return Ok(None),
        }
    }
    Ok(Some(false))
}

pub(super) fn metadata_frame_plan(
    slide: &Slide,
    options: &NormalizedExportOptions,
    job: &DicomExportInstanceJob<'_>,
) -> Result<(u32, FrameGrid), Error> {
    if options.semantics.transfer_syntax == TransferSyntax::JpegBaseline8Bit {
        let geometry = jpeg_baseline_route_frame_geometry(
            slide,
            job.level,
            job.coordinate,
            options.semantics.tile_size,
        )?;
        let frame_count = checked_frame_count_u32(geometry.tiles_across, geometry.tiles_down)?;
        Ok((frame_count, geometry.frame_grid()))
    } else {
        let grid = TileGrid::for_level(options, job.level)?;
        Ok((grid.frame_count_u32()?, grid.frame_grid()))
    }
}

pub(super) fn export_dicom_instance_jobs(
    slide: &Slide,
    request: &ExportRequest,
    options: &NormalizedExportOptions,
    metadata: &DicomMetadata,
    identity: &DicomExportIdentity,
    jobs: &[DicomExportInstanceJob<'_>],
) -> Result<Vec<InstanceReport>, Error> {
    if jobs.len() <= 1 {
        return export_dicom_instance_jobs_serial(
            slide, request, options, metadata, identity, jobs,
        );
    }

    if let Some(configured) = positive_usize_env(WSI_DICOM_EXPORT_INSTANCE_WORKERS_ENV)? {
        let workers = configured.max(1).min(jobs.len());
        if workers <= 1 {
            return export_dicom_instance_jobs_serial(
                slide, request, options, metadata, identity, jobs,
            );
        }
        return export_dicom_instance_jobs_parallel(
            slide, request, options, metadata, identity, jobs, workers,
        );
    }

    #[cfg(all(feature = "metal", target_os = "macos"))]
    if hybrid_lane::prefer_device_htj2k_rpcl_hybrid_export_lanes_enabled(options, jobs)? {
        return hybrid_lane::export_dicom_instance_jobs_prefer_device_htj2k_hybrid_lanes(
            slide, request, options, metadata, identity, jobs,
        );
    }

    let default_workers =
        default_export_instance_worker_count(options, jobs.len(), rayon::current_num_threads());
    if default_workers > 1 {
        // Limit concurrent instances without shrinking the pool used by their
        // nested tile decode/encode work to the number of pyramid levels.
        return super::cpu_batch::map_cpu_frames(jobs, default_workers, |job| {
            export_dicom_instance_job(slide, request, options, metadata, identity, job)
        });
    }

    export_dicom_instance_jobs_serial(slide, request, options, metadata, identity, jobs)
}

pub(super) fn export_dicom_instance_jobs_serial(
    slide: &Slide,
    request: &ExportRequest,
    options: &NormalizedExportOptions,
    metadata: &DicomMetadata,
    identity: &DicomExportIdentity,
    jobs: &[DicomExportInstanceJob<'_>],
) -> Result<Vec<InstanceReport>, Error> {
    if jobs.len() <= 1 || options.semantics.transfer_syntax == TransferSyntax::JpegBaseline8Bit {
        return jobs
            .iter()
            .map(|job| export_dicom_instance_job(slide, request, options, metadata, identity, job))
            .collect();
    }
    // Write each prepared instance (spool copy and sync) on a writer thread
    // while the next instance encodes.
    prepare_and_write_instances(
        jobs,
        |job| {
            let context = instance_export_context(options, metadata, identity, job);
            prepare_spooled_instance(slide, request, context)
        },
        PendingLosslessInstance::finish,
        || Error::DicomWrite {
            path: request.output_dir.clone(),
            message: "DICOM writer thread panicked".into(),
        },
    )
}

/// Runs `prepare` for each job in order on this thread and `write` for each
/// prepared instance on a writer thread, so one instance is written while the
/// next is prepared. At most one prepared instance waits.
///
/// The writer stops at its first failed write. Preparation then ends with the
/// next instance offered to the writer, and the writer's error is returned.
/// A failed `prepare` also ends preparation; its error is returned even when
/// a write failed too.
pub(super) fn prepare_and_write_instances<J, P: Send, R: Send>(
    jobs: impl IntoIterator<Item = J>,
    mut prepare: impl FnMut(J) -> Result<P, Error>,
    write: impl FnMut(P) -> Result<R, Error> + Send,
    writer_panicked: impl FnOnce() -> Error,
) -> Result<Vec<R>, Error> {
    std::thread::scope(|scope| {
        let (writer_tx, writer_rx) = std::sync::mpsc::sync_channel::<P>(1);
        // Stopping at the first failure drops the receiver.
        let writer = scope.spawn(move || {
            writer_rx
                .into_iter()
                .map(write)
                .collect::<Result<Vec<_>, _>>()
        });
        let mut prepared = Ok(());
        for job in jobs {
            match prepare(job) {
                Ok(pending) => {
                    // A closed channel means the writer failed, which ends
                    // preparation. Its error is reported below.
                    if writer_tx.send(pending).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    prepared = Err(error);
                    break;
                }
            }
        }
        drop(writer_tx);
        let written = writer.join().map_err(|_| writer_panicked())?;
        prepared?;
        written
    })
}

fn export_dicom_instance_jobs_parallel(
    slide: &Slide,
    request: &ExportRequest,
    options: &NormalizedExportOptions,
    metadata: &DicomMetadata,
    identity: &DicomExportIdentity,
    jobs: &[DicomExportInstanceJob<'_>],
    workers: usize,
) -> Result<Vec<InstanceReport>, Error> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .thread_name(|idx| format!("wsi-dicom-export-{idx}"))
        .build()
        .map_err(|err| Error::InvalidOptions {
            reason: format!("failed to initialize DICOM export worker pool: {err}"),
        })?;
    let mut reports = pool.install(|| {
        jobs.par_iter()
            .map(|job| {
                export_dicom_instance_job(slide, request, options, metadata, identity, job)
                    .map(|report| (job.ordinal, report))
            })
            .collect::<Result<Vec<_>, _>>()
    })?;
    reports.sort_by_key(|(ordinal, _)| *ordinal);
    Ok(reports.into_iter().map(|(_, report)| report).collect())
}

#[cfg(all(feature = "metal", target_os = "macos"))]
pub(super) fn dicom_instance_job_frame_count(
    options: &NormalizedExportOptions,
    job: &DicomExportInstanceJob<'_>,
) -> Result<u64, Error> {
    TileGrid::for_level(options, job.level)?.frame_count_u64()
}

pub(super) fn export_dicom_instance_job(
    slide: &Slide,
    request: &ExportRequest,
    options: &NormalizedExportOptions,
    metadata: &DicomMetadata,
    identity: &DicomExportIdentity,
    job: &DicomExportInstanceJob<'_>,
) -> Result<InstanceReport, Error> {
    let context = instance_export_context(options, metadata, identity, job);
    if options.semantics.transfer_syntax == TransferSyntax::JpegBaseline8Bit {
        export_jpeg_passthrough_instance(slide, request, context)
    } else {
        prepare_spooled_instance(slide, request, context)?.finish()
    }
}

/// Encode an instance of any transfer syntax but JPEG Baseline into its
/// spool, leaving the write to the caller.
fn prepare_spooled_instance<'a>(
    slide: &Slide,
    request: &ExportRequest,
    context: InstanceExportContext<'a>,
) -> Result<PendingLosslessInstance<'a>, Error> {
    if context.options.semantics.transfer_syntax == TransferSyntax::JpegLosslessSv1 {
        prepare_jpeg_lossless_instance(slide, request, context)
    } else {
        prepare_lossless_j2k_instance(slide, request, context)
    }
}

pub(super) fn instance_export_context<'a>(
    options: &'a NormalizedExportOptions,
    metadata: &'a DicomMetadata,
    identity: &'a DicomExportIdentity,
    job: &'a DicomExportInstanceJob<'a>,
) -> InstanceExportContext<'a> {
    InstanceExportContext {
        options,
        metadata,
        identity,
        instance_number: job.instance_number,
        coordinate: job.coordinate,
        level: job.level,
        per_frame_plan: job.per_frame_plan.as_ref(),
    }
}

/// The positive integer the environment variable `name` holds, or `None`
/// when it is unset or blank.
pub(super) fn positive_usize_env(name: &str) -> Result<Option<usize>, Error> {
    let value = match std::env::var(name) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(err) => {
            return Err(Error::InvalidOptions {
                reason: format!("{name} is not valid UTF-8: {err}"),
            });
        }
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let count = trimmed
        .parse::<usize>()
        .map_err(|_| Error::InvalidOptions {
            reason: format!("{name} must be a positive integer"),
        })?;
    if count == 0 {
        return Err(Error::InvalidOptions {
            reason: format!("{name} must be greater than zero"),
        });
    }
    Ok(Some(count))
}

pub(super) fn default_export_instance_worker_count(
    options: &NormalizedExportOptions,
    job_count: usize,
    rayon_threads: usize,
) -> usize {
    if job_count <= 1 {
        return 1;
    }
    if !options.execution.encode_backend.cpu_batch_safe() {
        return 1;
    }
    job_count.min(rayon_threads.saturating_sub(1).max(1)).max(1)
}
