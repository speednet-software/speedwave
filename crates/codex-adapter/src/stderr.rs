use speedwave_harness_protocol::{read_line, Line};
use std::io::{self, BufRead, Write};
use std::process::ChildStderr;

const MAX_STDERR_LINE_BYTES: usize = 16 * 1024;

pub(crate) fn spawn_forwarder(stderr: ChildStderr) {
    std::thread::spawn(move || {
        let _ = forward(io::BufReader::new(stderr), io::stderr());
    });
}

fn forward<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> io::Result<()> {
    loop {
        match read_line(&mut reader, MAX_STDERR_LINE_BYTES)? {
            Some(Line::Text(text)) => writeln!(writer, "{text}")?,
            Some(Line::TooLong(len)) => writeln!(writer, "a line of {len} bytes was left out")?,
            None => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
