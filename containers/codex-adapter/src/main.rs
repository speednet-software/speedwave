//! Binary of the Codex adapter.

use env_logger::{Builder, Env};
use speedwave_codex_adapter::{run, write_config, Config, Environment, DEFAULT_LOG_FILTER};
use std::io::{stdin, stdout, BufReader};
use std::process::ExitCode;

fn main() -> ExitCode {
    Builder::from_env(Env::default().default_filter_or(DEFAULT_LOG_FILTER)).init();
    if std::env::args().nth(1).as_deref() == Some("--write-config") {
        return match write_config(&Environment::from_process()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                log::error!("could not write the Codex configuration: {error}");
                ExitCode::FAILURE
            }
        };
    }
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
