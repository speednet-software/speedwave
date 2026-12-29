//! Binary of the Claude Code adapter.

use speedwave_claude_code_adapter::{run, Config};
use std::io::{stdin, stdout, BufReader};
use std::process::ExitCode;

fn main() -> ExitCode {
    env_logger::Builder::from_default_env().init();
    match run(
        Config::in_container(),
        BufReader::new(stdin()),
        stdout().lock(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("the adapter stopped: {}", error.kind());
            ExitCode::FAILURE
        }
    }
}
