use std::path::PathBuf;

use wsi_dicom::{
    run_export_workflow, ColorManagement, ExportOptions, ExportReport, ExportWorkflowRequest,
    MetadataInput,
};

use crate::cli_args::{AnnotationCliArgs, ExportCliArgs};
use crate::cli_output::print_cli_output;
use crate::cli_report::{format_report_summary, format_sustain_export_iteration_summary};
use crate::cli_sustain::{run_sustained, SustainConfig};

pub(crate) struct ConvertRequest {
    pub(crate) source: PathBuf,
    pub(crate) out: PathBuf,
    pub(crate) metadata: Option<PathBuf>,
    pub(crate) research_placeholder: bool,
    pub(crate) export_args: ExportCliArgs,
    pub(crate) annotation_args: AnnotationCliArgs,
    pub(crate) level: Option<u32>,
    pub(crate) json: bool,
}

/// The inputs `convert` and `sustain-convert` share. Both commands resolve
/// them here, in one order, so that they stop at the same first error: the
/// metadata selection, color management, then the export options.
struct ExportInputs {
    metadata: MetadataInput,
    color_management: ColorManagement,
    options: ExportOptions,
}

impl ExportInputs {
    fn resolve(
        metadata: Option<PathBuf>,
        research_placeholder: bool,
        export_args: &ExportCliArgs,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let metadata = MetadataInput::from_parts(metadata, research_placeholder)?;
        let color_management = export_args.color_management.resolve()?;
        let options = export_args.options()?;
        Ok(Self {
            metadata,
            color_management,
            options,
        })
    }
}

pub(crate) fn handle_convert(request: ConvertRequest) -> Result<(), Box<dyn std::error::Error>> {
    let ConvertRequest {
        source,
        out,
        metadata,
        research_placeholder,
        export_args,
        annotation_args,
        level,
        json,
    } = request;
    let inputs = ExportInputs::resolve(metadata, research_placeholder, &export_args)?;
    let mut workflow = ExportWorkflowRequest::new(
        source,
        out,
        inputs.options,
        inputs.color_management,
        inputs.metadata,
    );
    workflow.level_filter = level;
    workflow.annotations = annotation_args.options()?;
    let report = run_export_workflow(workflow)?;
    for skipped in &report.export.skipped_associated_images {
        eprintln!(
            "wsi-dicom: skipped associated image '{}': {}",
            skipped.name, skipped.reason
        );
    }
    print_cli_output(json, &report.export, format_report_summary)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_sustain_convert(
    source: PathBuf,
    out: PathBuf,
    metadata: Option<PathBuf>,
    research_placeholder: bool,
    export_args: ExportCliArgs,
    level: Option<u32>,
    iterations: u32,
    interval_ms: u64,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let ExportInputs {
        metadata,
        color_management,
        options,
    } = ExportInputs::resolve(metadata, research_placeholder, &export_args)?;
    // The iteration settings are this command's own, so they come after the
    // inputs it shares with `convert`.
    let config = SustainConfig::new(iterations, interval_ms)?;
    run_sustained(
        config,
        |iteration| {
            let output_dir = out.join(format!("iteration-{iteration:04}"));
            let mut workflow = ExportWorkflowRequest::new(
                source.clone(),
                output_dir,
                options.clone(),
                color_management.clone(),
                metadata.clone(),
            );
            workflow.level_filter = level;
            Ok(run_export_workflow(workflow)?.export)
        },
        |iteration, report| {
            let line = SustainExportIterationJson {
                mode: "convert",
                iteration: iteration.iteration,
                iterations: iteration.iterations,
                elapsed_micros: iteration.elapsed_micros,
                rss_bytes: iteration.rss_bytes,
                thermal_state: iteration.thermal_state.as_deref(),
                memory_pressure: iteration.memory_pressure.as_deref(),
                report,
            };
            Ok(print_cli_output(json, &line, |line| {
                format_sustain_export_iteration_summary(
                    line.iteration,
                    line.iterations,
                    line.report,
                    line.elapsed_micros,
                    line.rss_bytes,
                    line.thermal_state,
                    line.memory_pressure,
                )
            })?)
        },
    )
}

#[derive(serde::Serialize)]
struct SustainExportIterationJson<'a> {
    mode: &'static str,
    iteration: u32,
    iterations: u32,
    elapsed_micros: u128,
    rss_bytes: Option<u64>,
    thermal_state: Option<&'a str>,
    memory_pressure: Option<&'a str>,
    report: &'a ExportReport,
}
