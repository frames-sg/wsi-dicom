use super::*;
use crate::DoctorTool;

#[test]
fn doctor_reports_missing_tools_without_failing_non_strict_runs() {
    let report =
        doctor_dicom_environment_with_runner(&DoctorOptions::default(), &FakeRunner::default());

    assert!(report
        .tools
        .iter()
        .any(|tool| { tool.name == "dciodvfy" && tool.status == DoctorStatus::Missing }));
    assert!(!report.has_failures());
}

#[test]
fn doctor_fails_missing_baseline_tools_in_strict_mode() {
    let report = doctor_dicom_environment_with_runner(
        &DoctorOptions {
            strict: true,
            ..DoctorOptions::default()
        },
        &FakeRunner::default(),
    );

    assert!(report
        .tools
        .iter()
        .any(|tool| { tool.name == "dciodvfy" && tool.status == DoctorStatus::Failed }));
    assert!(report.tools.iter().any(|tool| {
        tool.name == "validate_iods" && tool.required && tool.status == DoctorStatus::Failed
    }));
    assert!(report.has_failures());
}

#[test]
fn doctor_runs_probe_for_found_commands() {
    let report = doctor_dicom_environment_with_runner(
        &DoctorOptions::default(),
        &FakeRunner::default().with_command("dciodvfy"),
    );

    let tool = report
        .tools
        .iter()
        .find(|tool| tool.name == "dciodvfy")
        .expect("dciodvfy doctor tool");
    assert_eq!(tool.status, DoctorStatus::Available);
    assert_eq!(tool.command, vec!["dciodvfy", "-version"]);
    assert!(tool.message.contains("probe passed"));
}

#[test]
fn doctor_fails_found_command_when_probe_fails() {
    let runner = FakeRunner::default().with_command("dciodvfy").with_outcome(
        "dciodvfy -version",
        CommandOutcome {
            return_code: Some(1),
            elapsed_millis: 0,
            success: false,
            timed_out: false,
            stdout: String::new(),
            stderr: "bad probe".to_string(),
            stdout_truncated: false,
            stderr_truncated: false,
        },
    );

    let report = doctor_dicom_environment_with_runner(&DoctorOptions::default(), &runner);

    assert!(report.tools.iter().any(|tool| {
        tool.name == "dciodvfy"
            && tool.status == DoctorStatus::Failed
            && tool.message.contains("probe failed")
    }));
    assert!(report.has_failures());
}

#[test]
fn doctor_probes_no_codec_tools() {
    let report =
        doctor_dicom_environment_with_runner(&DoctorOptions::default(), &FakeRunner::default());

    let names = report
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        ["dciodvfy", "dcentvfy", "validate_iods", "dcmvalidate"]
    );
}

#[test]
fn staged_dicom3tools_probe_requires_debug_build_or_explicit_env() {
    assert!(!super::staged_dicom3tools_probe_enabled_from(false, false));
    assert!(super::staged_dicom3tools_probe_enabled_from(true, false));
    assert!(super::staged_dicom3tools_probe_enabled_from(false, true));
}

#[test]
fn doctor_retains_probe_output_and_names_a_timed_out_probe() {
    let outcome = |timed_out: bool| CommandOutcome {
        return_code: None,
        elapsed_millis: 0,
        success: !timed_out,
        timed_out,
        stdout: "probe out".to_string(),
        stderr: "probe err".to_string(),
        stdout_truncated: false,
        stderr_truncated: false,
    };
    let runner = FakeRunner::default()
        .with_command("dciodvfy")
        .with_outcome("dciodvfy -version", outcome(false))
        .with_command("dcentvfy")
        .with_outcome("dcentvfy -version", outcome(true));

    let report = doctor_dicom_environment_with_runner(&DoctorOptions::default(), &runner);

    let tool = |name: &str, status, message: &str| DoctorTool {
        probe_stdout: "probe out".to_string(),
        probe_stderr: "probe err".to_string(),
        name: name.to_string(),
        required: true,
        status,
        command: vec![name.to_string(), "-version".to_string()],
        path: Some(PathBuf::from(name)),
        message: message.to_string(),
    };
    assert_eq!(
        report.tools[..2],
        [
            tool("dciodvfy", DoctorStatus::Available, "dciodvfy probe passed"),
            tool(
                "dcentvfy",
                DoctorStatus::Failed,
                "dcentvfy probe timed out after 5s"
            ),
        ]
    );
}

#[test]
fn doctor_fails_a_found_command_that_cannot_be_started() {
    struct Unlaunchable;

    impl ValidationCommandRunner for Unlaunchable {
        fn find_command(&self, name: &str) -> Option<PathBuf> {
            Some(PathBuf::from(name))
        }

        fn run(
            &self,
            _program: &Path,
            _args: &[OsString],
            _timeout: Duration,
            _max_output_bytes: usize,
        ) -> Result<CommandOutcome, std::io::Error> {
            Err(std::io::Error::other("exec format error"))
        }
    }

    let report = doctor_dicom_environment_with_runner(&DoctorOptions::default(), &Unlaunchable);

    assert_eq!(
        report.tools[2],
        DoctorTool {
            probe_stdout: String::new(),
            probe_stderr: String::new(),
            name: "validate_iods".to_string(),
            required: true,
            status: DoctorStatus::Failed,
            command: vec!["validate_iods".to_string(), "-h".to_string()],
            path: Some(PathBuf::from("validate_iods")),
            message: "failed to start validate_iods: exec format error".to_string(),
        }
    );
    assert_eq!(
        report.tools[3],
        DoctorTool {
            probe_stdout: String::new(),
            probe_stderr: String::new(),
            name: "dcmvalidate".to_string(),
            required: false,
            status: DoctorStatus::Skipped,
            command: Vec::new(),
            path: None,
            message: "dcmvalidate IOD path is not configured".to_string(),
        }
    );
    assert_eq!(
        (
            report.available_tools(),
            report.failed_tools(),
            report.missing_tools(),
            report.skipped_tools()
        ),
        (0, 3, 0, 1)
    );
}
