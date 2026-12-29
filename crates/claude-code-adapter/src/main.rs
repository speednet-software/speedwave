//! Binary of the Claude Code adapter.

use std::io::{stdin, stdout};
use std::process::ExitCode;

fn main() -> ExitCode {
    match speedwave_claude_code_adapter::relay(stdin().lock(), stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("the adapter stopped: {error}");
            ExitCode::FAILURE
        }
    }
}
