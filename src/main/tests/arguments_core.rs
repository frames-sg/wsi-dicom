use crate::cli_args::{resolve_export_transfer_syntax, Cli, Command, SelfTestArgs};
use crate::cli_output::cli_output_line;
use crate::cli_profile::effective_max_frames_per_level;
use clap::error::ErrorKind;
use clap::Parser;
use std::path::PathBuf;
use wsi_dicom::{ExportPreset, JpegDirectHtj2kProfile, MetadataInput, TransferSyntax};

#[derive(serde::Serialize)]
struct SampleCliOutput {
    value: u8,
}

#[test]
fn cli_version_flag_matches_the_package_version() {
    let error = Cli::try_parse_from(["wsi-dicom", "--version"]).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::DisplayVersion);
    assert_eq!(
        error.to_string(),
        format!("wsi-dicom {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn cli_output_line_formats_summary_or_json() {
    let sample = SampleCliOutput { value: 7 };

    let summary = cli_output_line(false, &sample, |_| "summary".to_string()).unwrap();
    assert_eq!(summary, "summary");

    let json = cli_output_line(true, &sample, |_| "summary".to_string()).unwrap();
    assert_eq!(json, r#"{"value":7}"#);
}

#[test]
fn cli_requires_metadata_or_explicit_research_placeholder() {
    let err = MetadataInput::from_parts(None, false).unwrap_err();
    assert!(err.to_string().contains("metadata"));

    let metadata = MetadataInput::from_parts(None, true).unwrap();

    assert!(matches!(metadata, MetadataInput::ResearchPlaceholder));
}

#[test]
fn cli_coverage_full_frame_coverage_overrides_bounded_frame_count() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "coverage",
        "source.svs",
        "--max-frames-per-level",
        "1",
        "--full-frame-coverage",
    ])
    .unwrap();

    let Command::Coverage { sampling, .. } = cli.command else {
        panic!("expected coverage command");
    };

    assert_eq!(
        effective_max_frames_per_level(sampling.max_frames_per_level, sampling.full_frame_coverage),
        u64::MAX
    );
}

#[test]
fn cli_coverage_accepts_max_level_elapsed_limit_ms() {
    let max_level_ms = super::parsed_max_level_ms(&[
        "wsi-dicom",
        "coverage",
        "source.svs",
        "--max-level-ms",
        "250",
    ]);

    assert_eq!(max_level_ms, Some(250));
}

#[test]
fn cli_coverage_accepts_source_device_decode_opt_in() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "coverage",
        "source.svs",
        "--source-device-decode",
    ])
    .unwrap();

    let Command::Coverage { encode, .. } = cli.command else {
        panic!("expected coverage command");
    };

    assert!(encode.source_device_decode);
}

#[test]
fn cli_convert_accepts_source_device_decode_opt_in() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--source-device-decode",
    ])
    .unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };

    assert!(export.encode.source_device_decode);
}

#[test]
fn cli_convert_defers_transfer_syntax_when_omitted() {
    let cli = Cli::try_parse_from(["wsi-dicom", "convert", "source.svs", "--out", "out"]).unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };

    assert_eq!(export.preset, ExportPreset::LosslessReview);
    assert_eq!(export.encode.transfer_syntax, None);
}

#[test]
fn cli_convert_accepts_fast_jpeg_preset() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--preset",
        "fast-jpeg",
    ])
    .unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };

    assert_eq!(export.preset, ExportPreset::FastJpeg);
}

#[test]
fn cli_convert_rejects_metadata_and_research_placeholder_conflict() {
    let err = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--metadata",
        "metadata.json",
        "--research-placeholder",
    ])
    .unwrap_err();

    assert!(err.to_string().contains("cannot be used with"));
}

#[test]
fn cli_sustain_convert_accepts_fast_jpeg_preset() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "sustain-convert",
        "source.svs",
        "--out",
        "out",
        "--preset",
        "fast-jpeg",
    ])
    .unwrap();

    let Command::SustainConvert { export, .. } = cli.command else {
        panic!("expected sustain-convert command");
    };

    assert_eq!(export.preset, ExportPreset::FastJpeg);
}

#[test]
fn fast_jpeg_preset_rejects_explicit_transfer_syntax() {
    let err = resolve_export_transfer_syntax(
        ExportPreset::FastJpeg,
        Some(TransferSyntax::Htj2kLosslessRpcl),
    )
    .unwrap_err();

    assert!(err
        .to_string()
        .contains("--preset fast-jpeg cannot be combined with --transfer-syntax"));
}

#[test]
fn export_preset_resolves_default_lossless_and_fast_jpeg() {
    assert_eq!(
        resolve_export_transfer_syntax(ExportPreset::LosslessReview, None).unwrap(),
        TransferSyntax::Htj2kLosslessRpcl
    );
    assert_eq!(
        resolve_export_transfer_syntax(ExportPreset::FastJpeg, None).unwrap(),
        TransferSyntax::JpegBaseline8Bit
    );
}

#[test]
fn cli_convert_defaults_tile_size_to_512() {
    let cli = Cli::try_parse_from(["wsi-dicom", "convert", "source.svs", "--out", "out"]).unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };

    assert_eq!(export.encode.tile_size, 512);
    assert_eq!(export.max_instance_metadata_mib, 256);
    assert_eq!(export.max_total_metadata_mib, 1024);
}

#[test]
fn cli_convert_metadata_budgets_are_checked_and_converted_to_bytes() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--max-instance-metadata-mib",
        "64",
        "--max-total-metadata-mib",
        "512",
    ])
    .unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };
    let options = export.options().unwrap();
    assert_eq!(options.max_instance_metadata_bytes, 64 * 1024 * 1024);
    assert_eq!(options.max_total_metadata_bytes, 512 * 1024 * 1024);

    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--max-instance-metadata-mib",
        &u64::MAX.to_string(),
    ])
    .unwrap();
    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };
    assert!(export.options().is_err());
}

#[test]
fn cli_convert_accepts_jpeg_lossless_sv1_transfer_syntax() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--transfer-syntax",
        "jpeg-lossless-sv1",
    ])
    .unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };

    assert_eq!(
        export.options().unwrap().transfer_syntax,
        TransferSyntax::JpegLosslessSv1
    );
    assert_eq!(
        serde_json::to_string(&TransferSyntax::JpegLosslessSv1).unwrap(),
        "\"jpeg-lossless-sv1\""
    );
}

#[test]
fn cli_convert_preserves_explicit_htj2k_lossless_rpcl() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--transfer-syntax",
        "htj2k-lossless-rpcl",
    ])
    .unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };

    assert_eq!(
        export.encode.transfer_syntax,
        Some(TransferSyntax::Htj2kLosslessRpcl)
    );
}

#[test]
fn cli_convert_accepts_explicit_htj2k_97_profile() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "convert",
        "source.svs",
        "--out",
        "out",
        "--transfer-syntax",
        "htj2k",
        "--jpeg-direct-htj2k-profile",
        "97",
    ])
    .unwrap();

    let Command::Convert { export, .. } = cli.command else {
        panic!("expected convert command");
    };

    assert_eq!(export.encode.transfer_syntax, Some(TransferSyntax::Htj2k));
    assert_eq!(
        export.encode.jpeg_direct_htj2k_profile,
        Some(JpegDirectHtj2kProfile::Lossy97)
    );
}

#[test]
fn cli_validate_accepts_validation_options() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "validate",
        "dicom-out",
        "--strict",
        "--json",
        "--dcmvalidate-iod",
        "vl-wsi.xml",
        "--command-timeout-secs",
        "12",
    ])
    .unwrap();

    let Command::Validate(crate::cli_args::ValidateArgs {
        path,
        strict,
        json,
        dcmvalidate_iod,
        command_timeout_secs,
        ..
    }) = cli.command
    else {
        panic!("expected validate command");
    };

    assert_eq!(path, PathBuf::from("dicom-out"));
    assert!(strict);
    assert!(json);
    assert_eq!(dcmvalidate_iod, Some(PathBuf::from("vl-wsi.xml")));
    assert_eq!(command_timeout_secs, 12);
}

#[test]
fn cli_validate_defaults() {
    let cli = Cli::try_parse_from(["wsi-dicom", "validate", "dicom-out"]).unwrap();

    let Command::Validate(crate::cli_args::ValidateArgs {
        strict,
        json,
        dcmvalidate_iod,
        command_timeout_secs,
        ..
    }) = cli.command
    else {
        panic!("expected validate command");
    };

    assert!(!strict);
    assert!(!json);
    assert_eq!(dcmvalidate_iod, None);
    assert_eq!(command_timeout_secs, 60);
}

#[test]
fn cli_rejects_removed_external_decoder_flags() {
    for args in [
        &["wsi-dicom", "validate", "dicom-out", "--htj2k-decoder", "x"][..],
        &[
            "wsi-dicom",
            "validate",
            "dicom-out",
            "--max-pixel-frames",
            "1",
        ],
        &["wsi-dicom", "doctor", "--htj2k-decoder", "x"],
        &["wsi-dicom", "self-test", "--htj2k-decoder", "x"],
    ] {
        assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
    }
}

#[test]
fn cli_doctor_accepts_reviewer_tooling_options() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "doctor",
        "--strict",
        "--json",
        "--dcmvalidate-iod",
        "vl-wsi.xml",
    ])
    .unwrap();

    let Command::Doctor {
        strict,
        json,
        dcmvalidate_iod,
    } = cli.command
    else {
        panic!("expected doctor command");
    };

    assert!(strict);
    assert!(json);
    assert_eq!(dcmvalidate_iod, Some(PathBuf::from("vl-wsi.xml")));
}

#[test]
fn cli_self_test_accepts_reviewer_evidence_options() {
    let cli = Cli::try_parse_from([
        "wsi-dicom",
        "self-test",
        "--strict",
        "--json",
        "--out",
        "evidence",
        "--keep-output",
        "--dcmvalidate-iod",
        "vl-wsi.xml",
        "--command-timeout-secs",
        "12",
    ])
    .unwrap();

    let Command::SelfTest(SelfTestArgs {
        strict,
        json,
        out,
        keep_output,
        dcmvalidate_iod,
        command_timeout_secs,
        ..
    }) = cli.command
    else {
        panic!("expected self-test command");
    };

    assert!(strict);
    assert!(json);
    assert_eq!(out, Some(PathBuf::from("evidence")));
    assert!(keep_output);
    assert_eq!(dcmvalidate_iod, Some(PathBuf::from("vl-wsi.xml")));
    assert_eq!(command_timeout_secs, 12);
}

/// The description each subcommand shows, in the order the help lists them.
/// A subcommand with no entry here, or one whose description comes from a
/// flattened argument group, fails the test below.
const SUBCOMMAND_DESCRIPTIONS: &[(&str, &str)] = &[
    (
        "convert",
        "Converts a whole-slide image to DICOM VL Whole Slide Microscopy Image files in the --out directory",
    ),
    (
        "calibration",
        "Inspect or package governed scanner ICC calibration profiles",
    ),
    (
        "calibration inspect",
        "Validate an existing ICC profile and print its digest and DICOM suitability",
    ),
    (
        "calibration create",
        "Package an existing vendor- or target-generated ICC profile into a portable registry",
    ),
    (
        "profile",
        "Profiles frame routing and encoding for a bounded number of frames of one level, without writing DICOM",
    ),
    (
        "coverage",
        "Profiles frame routing and encoding for each exportable level of a slide, without writing DICOM",
    ),
    (
        "coverage-corpus",
        "Runs the `coverage` profile on every whole-slide image file found under a directory",
    ),
    (
        "sustain-convert",
        "Repeats `convert`, writing each iteration to its own directory under --out, and reports each iteration's time, memory use and the host's thermal and memory-pressure state",
    ),
    (
        "sustain",
        "Repeats `coverage`, and reports each iteration's memory use and the host's thermal and memory-pressure state",
    ),
    (
        "validate",
        "Validates a DICOM file, or every DICOM file under a directory, against the pinned DICOM edition",
    ),
    (
        "validate-json",
        "Validates a DICOM JSON document (PS3.18 Annex F), such as a saved Retrieve Metadata response, and each of its Data Sets as a file",
    ),
    (
        "dicomweb",
        "Checks a DICOMweb origin server against PS3.18 for the transactions a whole-slide viewer uses, and validates what it returns",
    ),
    (
        "doctor",
        "Checks which of the external DICOM validators `validate` can run are installed and working",
    ),
    (
        "self-test",
        "Generates a tiny synthetic slide, converts it and validates the output, to check this installation end to end",
    ),
    (
        "requirements",
        "Lists every normative statement of the pinned DICOM edition in the VL WSI scope and how validation checks it",
    ),
];

/// `(command path, description)` of every subcommand below `command`, built-in
/// `help` aside, in help order.
fn subcommand_descriptions(command: &clap::Command, prefix: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for subcommand in command.get_subcommands() {
        if subcommand.get_name() == "help" {
            continue;
        }
        let path = format!("{prefix}{}", subcommand.get_name());
        let description = subcommand
            .get_about()
            .map(ToString::to_string)
            .unwrap_or_default();
        found.push((path.clone(), description));
        found.extend(subcommand_descriptions(subcommand, &format!("{path} ")));
    }
    found
}

/// The `name  description` rows under `Commands:` in a rendered help page.
fn listed_commands(help: &str) -> Vec<(String, String)> {
    help.lines()
        .skip_while(|line| *line != "Commands:")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .map(|line| {
            let line = line.trim();
            let (name, description) = line.split_once(' ').unwrap_or((line, ""));
            (name.to_string(), description.trim().to_string())
        })
        .filter(|(name, _)| name != "help")
        .collect()
}

#[test]
fn every_subcommand_shows_its_own_description_in_the_help() {
    use clap::CommandFactory;

    // Width 0 turns wrapping off, so the rendering does not depend on COLUMNS.
    let mut cli = Cli::command().term_width(0);
    cli.build();
    let expected = SUBCOMMAND_DESCRIPTIONS
        .iter()
        .map(|(path, description)| (path.to_string(), description.to_string()))
        .collect::<Vec<_>>();

    assert_eq!(subcommand_descriptions(&cli, ""), expected);

    let top_level = expected
        .iter()
        .filter(|(path, _)| !path.contains(' '))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        listed_commands(&cli.render_help().to_string()),
        top_level,
        "top-level help"
    );

    for (path, description) in &expected {
        let mut command = &mut cli;
        for name in path.split(' ') {
            command = command.find_subcommand_mut(name).unwrap();
        }
        for (page, help) in [
            ("-h", command.render_help().to_string()),
            ("--help", command.render_long_help().to_string()),
        ] {
            assert_eq!(
                help.lines().next(),
                Some(description.as_str()),
                "{path} {page}"
            );
            assert_eq!(
                help.lines().nth(1),
                Some(""),
                "{path} {page}: the description is one paragraph"
            );
        }
    }
}

#[test]
fn flattened_argument_groups_do_not_describe_the_command_they_join() {
    use crate::cli_args::{
        AnnotationCliArgs, ConformanceArgs, ConventionArgs, CoverageSamplingArgs, EncodeArgs,
        ExportCliArgs, GpuEncodeArgs, HttpArgs,
    };
    use crate::cli_calibration::ColorManagementArgs;

    fn description<T: clap::Args>() -> (Option<String>, Option<String>) {
        let command = T::augment_args(clap::Command::new("probe"));
        (
            command.get_about().map(ToString::to_string),
            command.get_long_about().map(ToString::to_string),
        )
    }

    for (group, description) in [
        ("AnnotationCliArgs", description::<AnnotationCliArgs>()),
        ("ColorManagementArgs", description::<ColorManagementArgs>()),
        ("ConformanceArgs", description::<ConformanceArgs>()),
        ("ConventionArgs", description::<ConventionArgs>()),
        (
            "CoverageSamplingArgs",
            description::<CoverageSamplingArgs>(),
        ),
        ("EncodeArgs", description::<EncodeArgs>()),
        ("ExportCliArgs", description::<ExportCliArgs>()),
        ("GpuEncodeArgs", description::<GpuEncodeArgs>()),
        ("HttpArgs", description::<HttpArgs>()),
    ] {
        assert_eq!(description, (None, None), "{group}");
    }
}
