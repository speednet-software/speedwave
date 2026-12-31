//! Binary of the OpenCode adapter.

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let _ = writeln!(
        std::io::stderr(),
        "the OpenCode adapter is not implemented yet"
    );
    ExitCode::FAILURE
}
