use crate::http_debug_collator::{opens_debug_block, Collator};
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
    let mut collator = Collator::default();
    let mut result = Ok(());
    let mut reading = true;
    while reading && result.is_ok() {
        match read_line(&mut reader, MAX_STDERR_LINE_BYTES) {
            Ok(Some(Line::Text(text))) => {
                result = write_lines(&mut writer, summarize(&mut collator, text));
            }
            Ok(Some(Line::TooLong(len))) => {
                result = writeln!(writer, "a line of {len} bytes was left out");
            }
            Ok(None) => reading = false,
            Err(error) => result = Err(error),
        }
    }
    result.and_then(|()| write_lines(&mut writer, collator.flush()))
}

fn summarize(collator: &mut Collator, text: String) -> Vec<String> {
    if collator.in_block() || opens_debug_block(&text) {
        collator.push(text)
    } else {
        let mut lines = collator.flush_all_pending_responses();
        lines.push(text);
        lines
    }
}

fn write_lines<W: Write>(writer: &mut W, lines: Vec<String>) -> io::Result<()> {
    lines.iter().try_for_each(|line| writeln!(writer, "{line}"))
}

#[cfg(test)]
mod tests;
