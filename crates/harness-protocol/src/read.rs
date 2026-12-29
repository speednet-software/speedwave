use std::io::{self, BufRead};

/// One line read under a size limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The line, without its line break.
    Text(String),
    /// The line was longer than the limit; its length in bytes. The rest of it is consumed.
    TooLong(usize),
}

/// Reads the next line, at most `limit` bytes of it held in memory; `None` at the end of input.
pub fn read_line<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<Option<Line>> {
    let mut kept: Vec<u8> = Vec::new();
    let mut total = 0usize;
    let mut seen_any = false;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        seen_any = true;
        let (take, found) = match chunk.iter().position(|b| *b == b'\n') {
            Some(at) => (at, true),
            None => (chunk.len(), false),
        };
        if total.saturating_add(take) <= limit {
            kept.extend_from_slice(&chunk[..take]);
        }
        total = total.saturating_add(take);
        let consumed = if found { take + 1 } else { take };
        reader.consume(consumed);
        if found {
            break;
        }
    }
    let line = if !seen_any {
        None
    } else if total > limit {
        Some(Line::TooLong(total))
    } else {
        Some(Line::Text(String::from_utf8_lossy(&kept).into_owned()))
    };
    Ok(line)
}
