use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use wsi_dicom::{
    AnnotationCoordinateSpace, AnnotationTarget, AssociatedImageExclusions, AssociatedImageKind,
    CodecValidation, EncodeBackendPreference, Error, ExportOptions, ExportPreset,
    JpegDirectHtj2kProfile, PixelReencodePolicy, QuPathAnnotationOptions, SourcePixelSpacingMm,
    TransferSyntax, UidPolicy,
};

use crate::cli_calibration::{CalibrationCommand, ColorManagementArgs};
#[derive(Debug, Parser)]
#[command(name = "wsi-dicom", version)]
#[command(about = "Convert wsi-rs-readable whole-slide images to DICOM VL WSI")]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Converts a whole-slide image to DICOM VL Whole Slide Microscopy Image
    /// files in the --out directory.
    Convert {
        source: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, conflicts_with = "research_placeholder")]
        metadata: Option<PathBuf>,
        #[arg(long)]
        research_placeholder: bool,
        #[command(flatten)]
        export: ExportCliArgs,
        #[command(flatten)]
        annotations: AnnotationCliArgs,
        #[arg(long)]
        level: Option<u32>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect or package governed scanner ICC calibration profiles.
    Calibration {
        #[command(subcommand)]
        command: CalibrationCommand,
    },
    /// Profiles frame routing and encoding for a bounded number of frames of
    /// one level, without writing DICOM.
    Profile {
        source: PathBuf,
        #[command(flatten)]
        encode: EncodeArgs,
        #[arg(long, default_value_t = 0)]
        level: u32,
        #[arg(long, default_value_t = 64)]
        max_frames: u64,
        #[arg(long)]
        json: bool,
    },
    /// Profiles frame routing and encoding for each exportable level of a
    /// slide, without writing DICOM.
    Coverage {
        source: PathBuf,
        #[command(flatten)]
        encode: EncodeArgs,
        #[command(flatten)]
        sampling: CoverageSamplingArgs,
        #[arg(long)]
        json: bool,
    },
    /// Runs the `coverage` profile on every whole-slide image file found
    /// under a directory.
    CoverageCorpus {
        root: PathBuf,
        #[command(flatten)]
        encode: EncodeArgs,
        #[command(flatten)]
        sampling: CoverageSamplingArgs,
        #[arg(long)]
        json: bool,
    },
    /// Repeats `convert`, writing each iteration to its own directory under
    /// --out, and reports each iteration's time, memory use and the host's
    /// thermal and memory-pressure state.
    SustainConvert {
        source: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, conflicts_with = "research_placeholder")]
        metadata: Option<PathBuf>,
        #[arg(long)]
        research_placeholder: bool,
        #[command(flatten)]
        export: ExportCliArgs,
        #[arg(long)]
        level: Option<u32>,
        #[arg(long, default_value_t = 5)]
        iterations: u32,
        #[arg(long, default_value_t = 0)]
        interval_ms: u64,
        #[arg(long)]
        json: bool,
    },
    /// Repeats `coverage`, and reports each iteration's memory use and the
    /// host's thermal and memory-pressure state.
    Sustain {
        source: PathBuf,
        #[command(flatten)]
        encode: EncodeArgs,
        #[command(flatten)]
        sampling: CoverageSamplingArgs,
        #[arg(long, default_value_t = 5)]
        iterations: u32,
        #[arg(long, default_value_t = 0)]
        interval_ms: u64,
        #[arg(long)]
        json: bool,
    },
    /// Validates a DICOM file, or every DICOM file under a directory, against
    /// the pinned DICOM edition.
    Validate(ValidateArgs),
    /// Validates a DICOM JSON document (PS3.18 Annex F), such as a saved
    /// Retrieve Metadata response, and each of its Data Sets as a file.
    ValidateJson(ValidateJsonArgs),
    /// Checks a DICOMweb origin server against PS3.18 for the transactions a
    /// whole-slide viewer uses, and validates what it returns.
    Dicomweb(DicomwebArgs),
    /// Checks which of the external DICOM validators `validate` can run are
    /// installed and working.
    Doctor {
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        dcmvalidate_iod: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Generates a tiny synthetic slide, converts it and validates the output,
    /// to check this installation end to end.
    SelfTest(SelfTestArgs),
    /// Lists every normative statement of the pinned DICOM edition in the VL
    /// WSI scope and how validation checks it.
    Requirements {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum AnnotationTargetArg {
    Ann,
    Seg,
    Sr,
}

impl From<AnnotationTargetArg> for AnnotationTarget {
    fn from(value: AnnotationTargetArg) -> Self {
        match value {
            AnnotationTargetArg::Ann => Self::Ann,
            AnnotationTargetArg::Seg => Self::Seg,
            AnnotationTargetArg::Sr => Self::Sr,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum AnnotationCoordinateSpaceArg {
    Level0Pixels,
    SourcePixels,
    SlideMm,
}

impl From<AnnotationCoordinateSpaceArg> for AnnotationCoordinateSpace {
    fn from(value: AnnotationCoordinateSpaceArg) -> Self {
        match value {
            AnnotationCoordinateSpaceArg::Level0Pixels => Self::Level0Pixels,
            AnnotationCoordinateSpaceArg::SourcePixels => Self::SourcePixels,
            AnnotationCoordinateSpaceArg::SlideMm => Self::SlideMillimeters,
        }
    }
}

#[derive(Debug, Clone, Default, Args)]
pub(crate) struct AnnotationCliArgs {
    /// QuPath GeoJSON export to convert after the WSI export succeeds.
    #[arg(
        long,
        value_name = "GEOJSON",
        requires_all = ["annotation_mapping", "annotation_target"]
    )]
    pub(crate) qupath_annotations: Option<PathBuf>,
    /// Explicit QuPath class/property to DICOM terminology mapping.
    #[arg(long, value_name = "JSON", requires = "qupath_annotations")]
    pub(crate) annotation_mapping: Option<PathBuf>,
    /// DICOM sidecar type to create; repeat to request multiple targets.
    #[arg(long, value_enum, requires = "qupath_annotations")]
    pub(crate) annotation_target: Vec<AnnotationTargetArg>,
    /// Coordinate convention used by the QuPath GeoJSON file.
    #[arg(long, value_enum, requires = "qupath_annotations")]
    pub(crate) annotation_coordinate_space: Option<AnnotationCoordinateSpaceArg>,
    /// Permit converter-supported lossy annotation normalizations.
    #[arg(long, requires = "qupath_annotations")]
    pub(crate) allow_lossy_annotations: bool,
}

impl AnnotationCliArgs {
    pub(crate) fn options(self) -> Result<Option<QuPathAnnotationOptions>, Error> {
        let Some(geojson_path) = self.qupath_annotations else {
            return Ok(None);
        };
        let mapping_path = self
            .annotation_mapping
            .ok_or_else(|| Error::InvalidOptions {
                reason: "--qupath-annotations requires --annotation-mapping".into(),
            })?;
        if self.annotation_target.is_empty() {
            return Err(Error::InvalidOptions {
                reason: "--qupath-annotations requires at least one --annotation-target".into(),
            });
        }
        let mut options = QuPathAnnotationOptions::new(
            geojson_path,
            mapping_path,
            self.annotation_target
                .into_iter()
                .map(AnnotationTarget::from)
                .collect(),
        );
        options.coordinate_space = self
            .annotation_coordinate_space
            .map(AnnotationCoordinateSpace::from)
            .unwrap_or_default();
        options.allow_lossy = self.allow_lossy_annotations;
        Ok(Some(options))
    }
}

#[derive(Debug, Args)]
pub(crate) struct SelfTestArgs {
    #[arg(long)]
    pub(crate) out: Option<PathBuf>,
    #[arg(long)]
    pub(crate) keep_output: bool,
    #[arg(long)]
    pub(crate) strict: bool,
    #[arg(long)]
    pub(crate) dcmvalidate_iod: Option<PathBuf>,
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) command_timeout_secs: u64,
    #[arg(long)]
    pub(crate) json: bool,
}

// How much of each level `coverage`, `coverage-corpus` and `sustain` sample.
//
// Not a doc comment, like the comment of every other group in this file that
// is flattened into a command: clap applies the doc comment of a flattened
// group to the command as its description, where it replaces or stands in
// for the command's own.
#[derive(Debug, Clone, Copy, Args)]
pub(crate) struct CoverageSamplingArgs {
    #[arg(long, default_value_t = 64)]
    pub(crate) max_frames_per_level: u64,
    #[arg(long)]
    pub(crate) full_frame_coverage: bool,
    #[arg(long)]
    pub(crate) max_levels: Option<u32>,
    #[arg(long)]
    pub(crate) max_level_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, Args)]
pub(crate) struct EncodeArgs {
    #[arg(long, value_enum, default_value_t = EncodeBackendPreference::Auto)]
    pub(crate) backend: EncodeBackendPreference,
    #[arg(long, default_value_t = 512)]
    pub(crate) tile_size: u32,
    #[arg(long, default_value_t = 90)]
    pub(crate) jpeg_quality: u8,
    /// Use optimal per-frame Huffman tables for re-encoded JPEG Baseline frames.
    #[arg(long)]
    pub(crate) jpeg_optimize_huffman: bool,
    /// Decode and re-encode compressed source frames that no compressed-domain
    /// route can preserve: never, only into lossless transfer syntaxes, or also
    /// into lossy ones (adds a lossy generation).
    #[arg(long, value_enum, default_value_t = PixelReencodePolicy::Lossless)]
    pub(crate) pixel_reencode: PixelReencodePolicy,
    #[arg(long, value_enum)]
    pub(crate) transfer_syntax: Option<TransferSyntax>,
    #[arg(long, value_enum)]
    pub(crate) jpeg_direct_htj2k_profile: Option<JpegDirectHtj2kProfile>,
    #[arg(long)]
    pub(crate) j2k_decomposition_levels: Option<u8>,
    #[arg(long, value_enum, default_value_t = CodecValidation::Disabled)]
    pub(crate) codec_validation: CodecValidation,
    #[arg(long)]
    pub(crate) source_device_decode: bool,
    #[command(flatten)]
    pub(crate) gpu_encode: GpuEncodeArgs,
}

impl EncodeArgs {
    pub(crate) fn source_aware_transfer_syntax(self) -> bool {
        self.transfer_syntax.is_none()
    }

    fn defaulted_transfer_syntax(self) -> TransferSyntax {
        self.transfer_syntax
            .unwrap_or(ExportOptions::default().transfer_syntax)
    }

    pub(crate) fn lossless_review_options(self) -> ExportOptions {
        self.options_with_transfer_syntax(
            ExportPreset::LosslessReview.options(self.tile_size, self.jpeg_quality),
            self.defaulted_transfer_syntax(),
        )
    }

    fn options_with_transfer_syntax(
        self,
        mut options: ExportOptions,
        transfer_syntax: TransferSyntax,
    ) -> ExportOptions {
        options.transfer_syntax = transfer_syntax;
        options.jpeg_direct_htj2k_profile = self.jpeg_direct_htj2k_profile.unwrap_or_else(|| {
            JpegDirectHtj2kProfile::default_for_transfer_syntax(transfer_syntax)
        });
        options.j2k_decomposition_levels = self.j2k_decomposition_levels;
        options.jpeg_optimize_huffman = self.jpeg_optimize_huffman;
        options.pixel_reencode = self.pixel_reencode;
        options.encode_backend = self.backend;
        options.codec_validation = self.codec_validation;
        options.source_device_decode = self.source_device_decode;
        self.gpu_encode.into_options_fields(&mut options);
        options
    }
}

#[derive(Debug, Clone, Args)]
pub(crate) struct ExportCliArgs {
    #[command(flatten)]
    pub(crate) encode: EncodeArgs,
    #[arg(long, value_enum, default_value_t = ExportPreset::LosslessReview)]
    pub(crate) preset: ExportPreset,
    #[command(flatten)]
    pub(crate) color_management: ColorManagementArgs,
    #[arg(long, value_enum, default_value_t = UidPolicy::Fresh)]
    pub(crate) uid_policy: UidPolicy,
    /// Governed level-zero spacing as ROW_MM,COLUMN_MM when source calibration is unavailable.
    #[arg(long, value_name = "ROW_MM,COLUMN_MM")]
    pub(crate) source_pixel_spacing_mm: Option<SourcePixelSpacingMm>,
    #[arg(long)]
    pub(crate) overwrite: bool,
    /// Associated images to leave out (comma-separated): label, overview,
    /// thumbnail, or all. All are written by default. The label and the
    /// overview, which shows part of the label, can carry patient identifiers.
    #[arg(long, value_enum, value_delimiter = ',', value_name = "KIND")]
    pub(crate) exclude_associated: Vec<AssociatedImageArg>,
    #[command(flatten)]
    pub(crate) conformance: ConformanceArgs,
    #[arg(long, default_value_t = 256)]
    pub(crate) max_instance_metadata_mib: u64,
    #[arg(long, default_value_t = 1024)]
    pub(crate) max_total_metadata_mib: u64,
}

impl ExportCliArgs {
    pub(crate) fn options(&self) -> Result<ExportOptions, Error> {
        let transfer_syntax =
            resolve_export_transfer_syntax(self.preset, self.encode.transfer_syntax)?;
        let mut options = self.encode.options_with_transfer_syntax(
            self.preset
                .options(self.encode.tile_size, self.encode.jpeg_quality),
            transfer_syntax,
        );
        options.uid_policy = self.uid_policy;
        options.source_pixel_spacing_mm = self.source_pixel_spacing_mm;
        options.overwrite = self.overwrite;
        options.exclude_associated = self.exclude_associated.iter().fold(
            AssociatedImageExclusions::NONE,
            |exclusions, kind| match kind {
                AssociatedImageArg::All => AssociatedImageExclusions::ALL,
                AssociatedImageArg::Label => exclusions.with(AssociatedImageKind::Label),
                AssociatedImageArg::Overview => exclusions.with(AssociatedImageKind::Overview),
                AssociatedImageArg::Thumbnail => exclusions.with(AssociatedImageKind::Thumbnail),
            },
        );
        options.conformance = self.conformance.level();
        options.max_instance_metadata_bytes = checked_metadata_mib_to_bytes(
            "max_instance_metadata_mib",
            self.max_instance_metadata_mib,
        )?;
        options.max_total_metadata_bytes =
            checked_metadata_mib_to_bytes("max_total_metadata_mib", self.max_total_metadata_mib)?;
        options.validate()?;
        Ok(options)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum AssociatedImageArg {
    Label,
    Overview,
    Thumbnail,
    All,
}

fn checked_metadata_mib_to_bytes(field: &str, value: u64) -> Result<u64, Error> {
    value
        .checked_mul(1024 * 1024)
        .ok_or_else(|| Error::InvalidOptions {
            reason: format!("{field} exceeds the u64 byte range"),
        })
}

#[derive(Debug, Clone, Copy, Default, Args)]
pub(crate) struct GpuEncodeArgs {
    #[arg(long)]
    pub(crate) gpu_encode_inflight_tiles: Option<usize>,
    #[arg(long)]
    pub(crate) gpu_encode_memory_mib: Option<u64>,
    #[arg(long)]
    pub(crate) gpu_pipeline_depth: Option<usize>,
    #[arg(long)]
    pub(crate) gpu_row_batch_rows: Option<usize>,
    #[arg(long)]
    pub(crate) gpu_row_batch_target_tiles: Option<usize>,
}

impl GpuEncodeArgs {
    fn into_options_fields(self, options: &mut ExportOptions) {
        options.gpu_encode_inflight_tiles = self.gpu_encode_inflight_tiles;
        options.gpu_encode_memory_mib = self.gpu_encode_memory_mib;
        options.gpu_pipeline_depth = self.gpu_pipeline_depth;
        options.gpu_row_batch_rows = self.gpu_row_batch_rows;
        options.gpu_row_batch_target_tiles = self.gpu_row_batch_target_tiles;
    }
}

pub(crate) fn resolve_export_transfer_syntax(
    preset: ExportPreset,
    transfer_syntax: Option<TransferSyntax>,
) -> Result<TransferSyntax, Error> {
    match (preset, transfer_syntax) {
        (ExportPreset::FastJpeg, Some(_)) => Err(Error::InvalidOptions {
            reason: "--preset fast-jpeg cannot be combined with --transfer-syntax".into(),
        }),
        (_, Some(transfer_syntax)) => Ok(transfer_syntax),
        (ExportPreset::LosslessReview, None) => Ok(TransferSyntax::Htj2kLosslessRpcl),
        (ExportPreset::FastJpeg, None) => Ok(TransferSyntax::JpegBaseline8Bit),
        (_, None) => Ok(TransferSyntax::Htj2kLosslessRpcl),
    }
}

#[derive(Debug, Args)]
pub(crate) struct ValidateArgs {
    pub(crate) path: PathBuf,
    #[arg(long)]
    pub(crate) strict: bool,
    #[arg(long)]
    pub(crate) dcmvalidate_iod: Option<PathBuf>,
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) command_timeout_secs: u64,
    /// Rule set: `general` or `core`.
    #[arg(long, default_value = "general", value_parser = validation_profile)]
    pub(crate) profile: wsi_dicom::ValidationProfile,
    #[arg(long, default_value_t = 1024 * 1024 * 1024)]
    pub(crate) max_input_bytes: u64,
    #[command(flatten)]
    pub(crate) conformance: ConformanceArgs,
    #[command(flatten)]
    pub(crate) conventions: ConventionArgs,
    #[arg(long)]
    pub(crate) json: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ValidateJsonArgs {
    pub(crate) path: PathBuf,
    /// Rule set: `general` or `core`.
    #[arg(long, default_value = "general", value_parser = validation_profile)]
    pub(crate) profile: wsi_dicom::ValidationProfile,
    #[command(flatten)]
    pub(crate) conformance: ConformanceArgs,
    /// The Transfer Syntax UID the Pixel Data is encoded in, if known;
    /// Metadata names none (PS3.18 10.4.1.1.2).
    #[arg(long, value_name = "UID")]
    pub(crate) transfer_syntax: Option<String>,
    /// Fetch the Values given as BulkDataURI, other than Pixel Data.
    #[arg(long)]
    pub(crate) fetch_bulkdata: bool,
    /// The Metadata request URL relative BulkDataURIs resolve against; a
    /// bearer token is sent to its origin only.
    #[arg(long, value_name = "URL", requires = "fetch_bulkdata")]
    pub(crate) bulkdata_base_url: Option<String>,
    #[command(flatten)]
    pub(crate) http: HttpArgs,
    #[arg(long, default_value_t = 256 * 1024 * 1024)]
    pub(crate) max_input_bytes: u64,
    #[command(flatten)]
    pub(crate) conventions: ConventionArgs,
    #[arg(long)]
    pub(crate) json: bool,
}

#[derive(Debug, Args)]
pub(crate) struct DicomwebArgs {
    /// Base URI of the Studies Service, e.g. https://host/dicomweb.
    pub(crate) base_url: String,
    /// Study to target; a slide's Study is searched for when absent.
    #[arg(long, value_name = "UID")]
    pub(crate) study: Option<String>,
    #[arg(long, value_name = "UID", requires = "study")]
    pub(crate) series: Option<String>,
    #[arg(long, value_name = "UID", requires = "series")]
    pub(crate) instance: Option<String>,
    /// Frame Numbers to retrieve (comma-separated); 1 and 2 by default.
    #[arg(long, value_delimiter = ',', value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) frames: Vec<u32>,
    /// Transactions to leave out (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',', value_name = "TRANSACTION")]
    pub(crate) skip: Vec<wsi_dicom::DicomWebTransaction>,
    /// Store this PS3.10 file with STOW-RS and read it back. This changes
    /// the server's state: use it only on a server you own.
    #[arg(long, value_name = "FILE")]
    pub(crate) allow_store: Option<PathBuf>,
    /// Ask for a 401 with an invalid bearer token and for a 405 with TRACE,
    /// to check their WWW-Authenticate and Allow fields. Off by default: a
    /// bad credential can raise alerts or lock an account, and security
    /// scanners flag TRACE.
    #[arg(long)]
    pub(crate) probe_error_responses: bool,
    /// Requests sent at most; a full run against a conforming server sends
    /// about 100.
    #[arg(long, default_value_t = 192, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) max_requests: u64,
    #[command(flatten)]
    pub(crate) http: HttpArgs,
    /// Rule set the retrieved objects are held to: `general` or `core`.
    #[arg(long, default_value = "general", value_parser = validation_profile)]
    pub(crate) profile: wsi_dicom::ValidationProfile,
    #[command(flatten)]
    pub(crate) conformance: ConformanceArgs,
    #[command(flatten)]
    pub(crate) conventions: ConventionArgs,
    #[arg(long)]
    pub(crate) json: bool,
}

// HTTP settings of DICOMweb requests. Not a doc comment: see
// `CoverageSamplingArgs`.
#[derive(Debug, Clone, Args)]
pub(crate) struct HttpArgs {
    /// Name of the environment variable that holds a bearer token; the token
    /// itself is never taken on the command line.
    #[arg(long, value_name = "ENV_VAR")]
    pub(crate) bearer_token_env: Option<String>,
    /// Timeout of each request, in seconds.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) timeout_secs: u64,
    /// Largest response body read, in MiB.
    #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) max_response_mib: u64,
    /// PEM file of the root certificates to trust instead of the Mozilla roots.
    #[arg(long, value_name = "PEM")]
    pub(crate) ca_file: Option<PathBuf>,
}

impl HttpArgs {
    pub(crate) fn options(&self) -> Result<wsi_dicom::DicomWebHttpOptions, Error> {
        let mut options = wsi_dicom::DicomWebHttpOptions::default();
        options.bearer_token_env = self.bearer_token_env.clone();
        options.timeout_secs = self.timeout_secs;
        options.max_response_bytes =
            checked_metadata_mib_to_bytes("max_response_mib", self.max_response_mib)?;
        options.ca_file = self.ca_file.clone();
        Ok(options)
    }
}

/// `--profile`; the edition-named profiles of earlier releases are pointed at
/// the profile that replaced them rather than reported as unknown.
fn validation_profile(value: &str) -> Result<wsi_dicom::ValidationProfile, String> {
    if value.starts_with("core-") {
        return Err(format!(
            "profile {value} is now `core`, which validates DICOM {}",
            wsi_dicom::DICOM_EDITION
        ));
    }
    <wsi_dicom::ValidationProfile as clap::ValueEnum>::from_str(value, false)
        .map_err(|_| format!("unknown profile {value}; possible values: general, core"))
}

// `--conventions` and `--fail-on-conventions`. Not a doc comment: see
// `CoverageSamplingArgs`.
#[derive(Debug, Clone, Default, Args)]
pub(crate) struct ConventionArgs {
    /// Convention profiles to check as well, comma-separated or repeated:
    /// wg26, ihe-dpia, ihe-dpia-pyramid, ihe-dpia-jpeg, ihe-dpia-complete, interop. They are
    /// reported apart from the DICOM checks.
    #[arg(long, value_enum, value_delimiter = ',', value_name = "PROFILE")]
    pub(crate) conventions: Vec<wsi_dicom::ConventionProfile>,
    /// Fail when a check of a selected convention profile fails, e.g. to
    /// gate CI on a profile. Advisories never fail.
    #[arg(long, requires = "conventions")]
    pub(crate) fail_on_conventions: bool,
}

impl ConventionArgs {
    pub(crate) fn apply(self, options: &mut wsi_dicom::ValidationOptions) {
        options.conventions = self.conventions.into_iter().collect();
        options.fail_on_conventions = self.fail_on_conventions;
    }
}

// `--optional` (the default) or `--required`. Not a doc comment: see
// `CoverageSamplingArgs`.
#[derive(Debug, Clone, Copy, Default, Args)]
pub(crate) struct ConformanceArgs {
    /// Also cover the optional VL WSI modules and attributes (the default).
    #[arg(long, conflicts_with = "required")]
    pub(crate) optional: bool,
    /// Cover only what the standard requires.
    #[arg(long)]
    pub(crate) required: bool,
}

impl ConformanceArgs {
    pub(crate) fn level(self) -> wsi_dicom::ConformanceLevel {
        if self.required {
            wsi_dicom::ConformanceLevel::Required
        } else {
            wsi_dicom::ConformanceLevel::Optional
        }
    }
}
