//! Writes the system configuration of OpenCode to standard output, for the image build.

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let written = serde_json::to_string_pretty(&speedwave_opencode_adapter::system_config())
        .is_ok_and(|text| writeln!(std::io::stdout().lock(), "{text}").is_ok());
    if written {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
