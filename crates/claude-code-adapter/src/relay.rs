use crate::parser::StreamParser;
use serde_json::Value;
use speedwave_harness_protocol::{encode_adapter_line, AdapterMessage, PROTOCOL_VERSION};
use std::io::{self, BufRead, Write};

/// Writes `ready`, then one protocol line for every message the `stream-json` lines of `input` translate to.
pub fn relay<R: BufRead, W: Write>(input: R, mut output: W) -> io::Result<()> {
    let ready = AdapterMessage::Ready {
        protocol_version: PROTOCOL_VERSION,
    };
    write_message(&mut output, &ready)?;
    let mut parser = StreamParser::new();
    for line in input.lines() {
        let line = line?;
        let Ok(parsed) = serde_json::from_str::<Value>(&line) else {
            log::debug!(
                "skipped a stream-json line that is not JSON ({} bytes)",
                line.len()
            );
            continue;
        };
        let (messages, _) = parser.parse_line(&parsed);
        for message in &messages {
            write_message(&mut output, message)?;
        }
    }
    output.flush()
}

fn write_message<W: Write>(output: &mut W, message: &AdapterMessage) -> io::Result<()> {
    match encode_adapter_line(message) {
        Ok(line) => output.write_all(line.as_bytes()),
        Err(error) => {
            log::warn!("dropped a message the protocol rejects: {error}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
