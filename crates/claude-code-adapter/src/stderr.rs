use speedwave_harness_protocol::{read_line, Line};
use std::io::{self, BufRead, Write};
use std::process::ChildStderr;

const MAX_STDERR_LINE_BYTES: usize = 16 * 1024;

pub(crate) fn spawn_forwarder(stderr: ChildStderr) {
    std::thread::spawn(move || {
        let _ = forward(io::BufReader::new(stderr), io::stderr().lock());
    });
}

fn forward<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> io::Result<()> {
    let mut result = Ok(());
    while result.is_ok() {
        result = match read_line(&mut reader, MAX_STDERR_LINE_BYTES) {
            Ok(Some(Line::Text(text))) => writeln!(writer, "{text}"),
            Ok(Some(Line::TooLong(len))) => {
                writeln!(writer, "a line of {len} bytes was left out")
            }
            Ok(None) => break,
            Err(error) => Err(error),
        };
    }
    result
}

#[cfg(test)]
mod tests;
