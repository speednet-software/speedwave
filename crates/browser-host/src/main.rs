//! Native messaging host `dev.speedwave.browser`: relays the Speedwave browser extension to Desktop's browser bridge.

mod framing;
mod locate;
mod relay;

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use speedwave_browser_protocol::MAX_FRAME_TO_EXTENSION;

fn main() -> ExitCode {
    let origin = std::env::args().nth(1).unwrap_or_default();
    let exe = std::env::current_exe().ok();
    let data_dir = exe.as_deref().and_then(locate::data_dir_from_exe);
    run(
        data_dir.as_deref(),
        &origin,
        io::stdin(),
        &mut io::stdout().lock(),
    )
}

fn run(
    data_dir: Option<&Path>,
    origin: &str,
    extension_in: impl Read + Send + 'static,
    extension_out: &mut impl Write,
) -> ExitCode {
    let bridge =
        data_dir.and_then(|dir| locate::first_live(&locate::bridge_lock_dir(dir), relay::connect));
    let Some(bridge) = bridge else {
        let error = relay::not_connected_error();
        let _ = framing::write_message(extension_out, error.as_bytes(), MAX_FRAME_TO_EXTENSION);
        return ExitCode::FAILURE;
    };
    match relay::relay(
        bridge,
        relay::host_hello(origin),
        extension_in,
        extension_out,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    fn written_frame(out: &[u8]) -> serde_json::Value {
        let body = framing::read_message(&mut &out[..], usize::MAX)
            .unwrap()
            .unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    #[test]
    fn without_a_data_dir_the_extension_gets_browser_not_connected() {
        let mut out = Vec::new();
        assert_eq!(run(None, "o", io::empty(), &mut out), ExitCode::FAILURE);
        assert_eq!(written_frame(&out)["type"], "error");
    }

    #[test]
    fn with_no_live_lock_the_extension_gets_browser_not_connected() {
        let data_dir = tempfile::tempdir().unwrap();
        let locks = locate::bridge_lock_dir(data_dir.path());
        std::fs::create_dir_all(&locks).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        std::fs::write(
            locks.join(format!("{port}.lock")),
            format!(r#"{{"addr":"127.0.0.1","port":{port},"token":"t"}}"#),
        )
        .unwrap();

        let mut out = Vec::new();
        assert_eq!(
            run(Some(data_dir.path()), "o", io::empty(), &mut out),
            ExitCode::FAILURE
        );
        let frame = written_frame(&out);
        assert_eq!(frame["type"], "error");
        assert_eq!(
            frame["body"].as_str().unwrap(),
            r#"{"code":"BROWSER_NOT_CONNECTED"}"#
        );
        assert_eq!(out.len(), 4 + relay::not_connected_error().len());
    }

    #[test]
    fn the_binary_and_the_makefile_use_the_protocol_host_name() {
        assert_eq!(
            env!("CARGO_BIN_NAME"),
            speedwave_browser_protocol::HOST_BINARY
        );
        let makefile = include_str!("../../../Makefile");
        let line = makefile
            .lines()
            .find(|line| line.starts_with("BROWSER_HOST_EXE :="))
            .unwrap();
        assert_eq!(
            line,
            format!(
                "BROWSER_HOST_EXE := {}$(if $(filter Windows_NT,$(OS)),.exe,)",
                speedwave_browser_protocol::HOST_BINARY
            )
        );
    }
}
