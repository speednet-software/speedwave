use std::io::{self, Read, Write};

#[derive(Debug)]
pub(crate) enum FramingError {
    TooLarge,
    Truncated,
    Io,
}

pub(crate) fn read_message(
    input: &mut impl Read,
    max: usize,
) -> Result<Option<Vec<u8>>, FramingError> {
    let mut header = [0u8; 4];
    let mut filled = 0;
    while filled < header.len() {
        match input.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(FramingError::Truncated),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(FramingError::Io),
        }
    }
    let len = usize::try_from(u32::from_le_bytes(header)).map_err(|_| FramingError::TooLarge)?;
    if len > max {
        return Err(FramingError::TooLarge);
    }
    let mut body = vec![0u8; len];
    input.read_exact(&mut body).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => FramingError::Truncated,
        _ => FramingError::Io,
    })?;
    Ok(Some(body))
}

pub(crate) fn write_message(
    output: &mut impl Write,
    body: &[u8],
    max: usize,
) -> Result<(), FramingError> {
    if body.len() > max {
        return Err(FramingError::TooLarge);
    }
    let len = u32::try_from(body.len()).map_err(|_| FramingError::TooLarge)?;
    output
        .write_all(&len.to_le_bytes())
        .and_then(|()| output.write_all(body))
        .and_then(|()| output.flush())
        .map_err(|_| FramingError::Io)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn framed(body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_message(&mut out, body, usize::MAX).unwrap();
        out
    }

    #[test]
    fn the_length_prefix_is_a_little_endian_u32() {
        assert_eq!(framed(b"{}"), [2, 0, 0, 0, b'{', b'}']);
        let long = vec![b'a'; 0x0102];
        assert_eq!(&framed(&long)[..4], &[0x02, 0x01, 0, 0]);
    }

    #[test]
    fn messages_round_trip_one_after_another() {
        let mut input =
            Cursor::new([framed(b"{\"a\":1}"), framed("{\"ą\":2}".as_bytes())].concat());
        assert_eq!(read_message(&mut input, 64).unwrap().unwrap(), b"{\"a\":1}");
        assert_eq!(
            read_message(&mut input, 64).unwrap().unwrap(),
            "{\"ą\":2}".as_bytes()
        );
        assert!(read_message(&mut input, 64).unwrap().is_none());
    }

    #[test]
    fn an_empty_message_is_read_as_empty() {
        let mut input = Cursor::new(framed(b""));
        assert_eq!(read_message(&mut input, 64).unwrap().unwrap(), b"");
    }

    #[test]
    fn a_message_at_the_limit_passes_and_one_byte_more_is_refused() {
        let mut at_limit = Cursor::new(framed(&[b'x'; 8]));
        assert_eq!(read_message(&mut at_limit, 8).unwrap().unwrap().len(), 8);
        let mut over = Cursor::new(framed(&[b'x'; 9]));
        assert!(matches!(
            read_message(&mut over, 8),
            Err(FramingError::TooLarge)
        ));
        let mut out = Vec::new();
        assert!(write_message(&mut out, &[b'x'; 8], 8).is_ok());
        assert!(matches!(
            write_message(&mut Vec::new(), &[b'x'; 9], 8),
            Err(FramingError::TooLarge)
        ));
    }

    #[test]
    fn an_oversized_header_is_refused_before_the_body_is_read() {
        let mut input = Cursor::new(u32::MAX.to_le_bytes().to_vec());
        assert!(matches!(
            read_message(&mut input, 1024),
            Err(FramingError::TooLarge)
        ));
    }

    #[test]
    fn a_truncated_header_or_body_is_an_error() {
        let mut header = Cursor::new(vec![5, 0]);
        assert!(matches!(
            read_message(&mut header, 64),
            Err(FramingError::Truncated)
        ));
        let mut body = Cursor::new(vec![5, 0, 0, 0, b'a', b'b']);
        assert!(matches!(
            read_message(&mut body, 64),
            Err(FramingError::Truncated)
        ));
    }
}
