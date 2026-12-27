use super::*;

/// Check local external DICOM validator availability.
pub fn doctor_dicom_environment(options: &DoctorOptions) -> DoctorReport {
    doctor_dicom_environment_with_runner(options, &SystemCommandRunner)
}

pub(crate) fn doctor_dicom_environment_with_runner(
    options: &DoctorOptions,
    runner: &impl ValidationCommandRunner,
) -> DoctorReport {
    let mut tools = VALIDATOR_DOCTOR_TOOLS
        .iter()
        .map(|tool| doctor_command_tool(runner, tool, options.strict))
        .collect::<Vec<_>>();

    tools.push(match &options.dcmvalidate_iod {
        Some(_iod) => doctor_command_tool(runner, &DCMVALIDATE_TOOL, options.strict),
        None => skipped_doctor_tool(
            "dcmvalidate",
            false,
            "dcmvalidate IOD path is not configured".to_string(),
        ),
    });

    DoctorReport { tools }
}

fn doctor_command_tool(
    runner: &impl ValidationCommandRunner,
    tool: &ValidatorToolSpec,
    strict: bool,
) -> DoctorTool {
    let args = tool
        .doctor_args
        .iter()
        .map(|arg| OsString::from(*arg))
        .collect::<Vec<_>>();
    let command = std::iter::once(tool.name.to_string())
        .chain(tool.doctor_args.iter().map(|arg| (*arg).to_string()))
        .collect::<Vec<_>>();
    let path = runner.find_command(tool.name);
    let probe = path
        .as_deref()
        .map(|path| runner.run(path, &args, DOCTOR_PROBE_TIMEOUT, 4 * 1024 * 1024));
    let (status, message, output) = match probe {
        None => {
            let status = if strict && tool.required {
                DoctorStatus::Failed
            } else {
                DoctorStatus::Missing
            };
            (status, format!("{} not found", tool.name), None)
        }
        Some(Err(source)) => (
            DoctorStatus::Failed,
            format!("failed to start {}: {source}", tool.name),
            None,
        ),
        Some(Ok(outcome)) => {
            let (status, message) = if outcome.timed_out {
                (
                    DoctorStatus::Failed,
                    format!(
                        "{} probe timed out after {}",
                        tool.name,
                        format_timeout(DOCTOR_PROBE_TIMEOUT)
                    ),
                )
            } else if outcome.success {
                (
                    DoctorStatus::Available,
                    format!("{} probe passed", tool.name),
                )
            } else {
                (DoctorStatus::Failed, format!("{} probe failed", tool.name))
            };
            (status, message, Some((outcome.stdout, outcome.stderr)))
        }
    };
    let (probe_stdout, probe_stderr) = output.unwrap_or_default();
    DoctorTool {
        probe_stdout,
        probe_stderr,
        name: tool.name.to_string(),
        required: tool.required,
        status,
        command,
        path,
        message,
    }
}

fn skipped_doctor_tool(name: &str, required: bool, message: String) -> DoctorTool {
    DoctorTool {
        probe_stdout: String::new(),
        probe_stderr: String::new(),
        name: name.to_string(),
        required,
        status: DoctorStatus::Skipped,
        command: Vec::new(),
        path: None,
        message,
    }
}
