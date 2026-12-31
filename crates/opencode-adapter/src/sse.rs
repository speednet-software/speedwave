use std::io::{self, BufRead};

use speedwave_harness_protocol::{read_line, Line, MAX_LINE_BYTES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Frame {
    Data(String),
    Oversize,
}

pub(crate) struct FrameReader<R: BufRead> {
    input: R,
    limit: usize,
}

impl<R: BufRead> FrameReader<R> {
    pub(crate) fn new(input: R) -> Self {
        Self::with_limit(input, MAX_LINE_BYTES)
    }

    fn with_limit(input: R, limit: usize) -> Self {
        Self { input, limit }
    }

    pub(crate) fn next_frame(&mut self) -> io::Result<Option<Frame>> {
        let mut data: Vec<String> = Vec::new();
        let mut size = 0usize;
        let mut oversize = false;
        let frame = loop {
            let Some(line) = read_line(&mut self.input, self.limit)? else {
                break None;
            };
            match line {
                Line::TooLong(_) => oversize = true,
                Line::Text(text) if text.is_empty() || text == "\r" => {
                    if oversize {
                        break Some(Frame::Oversize);
                    }
                    if !data.is_empty() {
                        break Some(Frame::Data(data.join("\n")));
                    }
                }
                Line::Text(text) => {
                    if let Some(value) = data_value(&text) {
                        size = size.saturating_add(value.len() + 1);
                        oversize |= size > self.limit;
                        if !oversize {
                            data.push(value.to_string());
                        }
                    }
                }
            }
        };
        Ok(frame)
    }
}

fn data_value(line: &str) -> Option<&str> {
    let value = line.strip_prefix("data:")?;
    let value = value.strip_prefix(' ').unwrap_or(value);
    Some(value.trim_end_matches('\r'))
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

    use std::io::Cursor;

    use super::*;

    fn frames(text: &str, limit: usize) -> Vec<Frame> {
        let mut reader = FrameReader::with_limit(Cursor::new(text.as_bytes().to_vec()), limit);
        let mut out = Vec::new();
        while let Some(frame) = reader.next_frame().unwrap() {
            out.push(frame);
        }
        out
    }

    #[test]
    fn a_frame_is_the_data_lines_up_to_a_blank_line() {
        let text = "id: 1\nevent: a\ndata: {\"x\":1}\n\n: keepalive\n\ndata: one\ndata: two\n\n";

        assert_eq!(
            frames(text, 1024),
            vec![
                Frame::Data("{\"x\":1}".into()),
                Frame::Data("one\ntwo".into())
            ]
        );
    }

    #[test]
    fn crlf_line_breaks_are_accepted() {
        assert_eq!(
            frames("data: a\r\n\r\ndata: b\r\n\r\n", 1024),
            vec![Frame::Data("a".into()), Frame::Data("b".into())]
        );
    }

    #[test]
    fn a_frame_cut_by_the_end_of_the_stream_is_dropped() {
        assert_eq!(
            frames("data: a\n\ndata: half", 1024),
            vec![Frame::Data("a".into())]
        );
    }

    #[test]
    fn an_oversize_line_or_frame_is_reported_and_the_next_frame_still_reads() {
        let long = "x".repeat(40);
        let text = format!(
            "data: {long}\n\ndata: a\ndata: {}\n\ndata: ok\n\n",
            "y".repeat(31)
        );

        assert_eq!(
            frames(&text, 32),
            vec![Frame::Oversize, Frame::Oversize, Frame::Data("ok".into())]
        );
    }
}
