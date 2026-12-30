//! Binary of the Claude Code adapter.

use env_logger::{Builder, Env};
use speedwave_claude_code_adapter::{run, Config, DEFAULT_LOG_FILTER};
use std::io::{stdin, stdout, BufReader};
use std::process::ExitCode;

fn main() -> ExitCode {
    Builder::from_env(Env::default().default_filter_or(DEFAULT_LOG_FILTER)).init();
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
