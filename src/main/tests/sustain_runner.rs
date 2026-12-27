use crate::cli_args::Cli;
use crate::cli_sustain::SustainConfig;
use clap::Parser;

#[test]
fn sustain_config_rejects_zero_iterations() {
    let error = SustainConfig::new(0, 10).unwrap_err();
    assert!(error.to_string().contains("iterations > 0"));
}

#[test]
fn sustain_interval_is_not_applied_after_the_final_iteration() {
    let config = SustainConfig::new(3, 10).unwrap();
    assert!(config.should_pause_after(1));
    assert!(config.should_pause_after(2));
    assert!(!config.should_pause_after(3));
}

/// The error a command line stops at. Every line here is invalid, so the
/// command fails while validating its inputs, before it reads or writes.
fn first_error(arguments: &[&str]) -> String {
    let cli = Cli::try_parse_from(arguments.iter().copied()).unwrap();
    crate::dispatch(cli.command).unwrap_err().to_string()
}

/// A sustained command validates the inputs it shares with the command it
/// repeats first and in that command's order, so that both stop at the same
/// error; its own iteration settings come after.
#[test]
fn a_sustained_command_reports_the_first_error_of_the_command_it_repeats() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("missing.svs");
    let out = directory.path().join("out");
    let (source, out) = (source.to_str().unwrap(), out.to_str().unwrap());
    const BAD_COLOR: [&str; 2] = ["--icc-conflict", "prefer-source"];
    const BAD_OPTIONS: [&str; 4] = ["--preset", "fast-jpeg", "--transfer-syntax", "htj2k"];
    const NO_ITERATIONS: [&str; 2] = ["--iterations", "0"];
    let export = |command: &'static str, extra: &[&[&'static str]]| {
        let mut arguments = vec!["wsi-dicom", command, source, "--out", out];
        arguments.extend(extra.iter().flat_map(|flags| flags.iter().copied()));
        first_error(&arguments)
    };
    for (shared, expected) in [
        // Color management is resolved before the export options.
        (
            vec![&["--research-placeholder"][..], &BAD_COLOR, &BAD_OPTIONS],
            "--icc-conflict applies only with",
        ),
        // The metadata selection comes before both.
        (
            vec![&BAD_COLOR[..], &BAD_OPTIONS],
            "provide metadata JSON or explicitly select research placeholder metadata",
        ),
        (
            vec![&["--research-placeholder"][..], &BAD_OPTIONS],
            "--preset fast-jpeg cannot be combined with --transfer-syntax",
        ),
    ] {
        let convert = export("convert", &shared);
        assert!(convert.contains(expected), "convert: {convert}");
        assert_eq!(export("sustain-convert", &shared), convert);
        let mut sustained = shared.clone();
        sustained.push(&NO_ITERATIONS);
        assert_eq!(export("sustain-convert", &sustained), convert);
    }
    assert!(export(
        "sustain-convert",
        &[&["--research-placeholder"], &NO_ITERATIONS]
    )
    .contains("sustain iterations > 0 are required"));

    let coverage = first_error(&["wsi-dicom", "coverage", source, "--max-level-ms", "0"]);
    assert!(
        coverage.contains("--max-level-ms must be greater than 0"),
        "{coverage}"
    );
    for iterations in ["5", "0"] {
        let sustain = first_error(&[
            "wsi-dicom",
            "sustain",
            source,
            "--max-level-ms",
            "0",
            "--iterations",
            iterations,
        ]);
        assert_eq!(sustain, coverage, "--iterations {iterations}");
    }
    assert!(
        first_error(&["wsi-dicom", "sustain", source, "--iterations", "0"])
            .contains("sustain iterations > 0 are required")
    );
}
