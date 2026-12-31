/// Current protocol version.
pub const PROTOCOL_CURRENT: u32 = 1;

/// Previous protocol version.
pub const PROTOCOL_PREVIOUS: Option<u32> = None;

/// Frame limit in both directions, in bytes.
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Frame limit before `auth.ok`, in bytes.
pub const MAX_HANDSHAKE_FRAME_BYTES: usize = 4096;

/// Highest frame sequence number, safe in JSON.
pub const MAX_SEQ: u64 = 9_007_199_254_740_991;

/// Messages of one history page.
pub const MAX_HISTORY_PAGE: usize = 30;

/// Validity of a pairing window, in seconds.
pub const PAIRING_WINDOW_SECS: u64 = 120;

/// Text limit of `message.send` and `queue.set`, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 1_000_000;

/// Answer limit of `question.answer`, in bytes.
pub const MAX_ANSWER_BYTES: usize = 12 * 1024;

/// Questions of one `question.asked`.
pub const MAX_QUESTIONS: usize = 4;

/// Device name limit, in characters.
pub const MAX_DEVICE_NAME_CHARS: usize = 64;

/// Pairings a Desktop keeps.
pub const MAX_PAIRINGS: usize = 10;

/// Addresses in a QR code.
pub const MAX_QR_ADDRS: usize = 8;

/// Purpose of the Desktop pairing key pair.
pub const PAIRING_ECDH_PURPOSE: &str = "remote-pairing-ecdh";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limits_have_their_agreed_values() {
        assert_eq!(MAX_FRAME_BYTES, 4_194_304);
        assert_eq!(MAX_HANDSHAKE_FRAME_BYTES, 4096);
        assert_eq!(MAX_SEQ, 9_007_199_254_740_991);
        assert_eq!(MAX_SEQ, (1 << 53) - 1);
        assert_eq!(MAX_HISTORY_PAGE, 30);
        assert_eq!(PROTOCOL_CURRENT, 1);
        assert_eq!(PROTOCOL_PREVIOUS, None);
        assert_eq!(PAIRING_WINDOW_SECS, 120);
        assert_eq!(MAX_MESSAGE_BYTES, 1_000_000);
        assert_eq!(MAX_ANSWER_BYTES, 12_288);
        assert_eq!(MAX_QUESTIONS, 4);
        assert_eq!(MAX_DEVICE_NAME_CHARS, 64);
        assert_eq!(MAX_PAIRINGS, 10);
        assert_eq!(MAX_QR_ADDRS, 8);
        assert_eq!(PAIRING_ECDH_PURPOSE, "remote-pairing-ecdh");
    }
}
