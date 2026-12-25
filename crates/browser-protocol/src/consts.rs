/// Native messaging host name.
pub const NATIVE_HOST_NAME: &str = "dev.speedwave.browser";

pub(crate) const UNPACKED_EXTENSION_ID: &str = "idfhaokoogcmdgjaippibfcflfaoafda";

/// Allowed extension ids.
pub const ALLOWED_EXTENSION_IDS: &[&str] = &[UNPACKED_EXTENSION_ID];

/// Header of the bridge token.
pub const BRIDGE_AUTH_HEADER: &str = "x-speedwave-browser-authorization";

/// Frame limit to the extension, in bytes.
pub const MAX_FRAME_TO_EXTENSION: usize = 512 * 1024;

/// Frame limit to Desktop, in bytes.
pub const MAX_FRAME_TO_DESKTOP: usize = 8 * 1024 * 1024;

/// Page text limit of one `read_page` result, in characters.
pub const MAX_PAGE_TEXT_CHARS: usize = 48_000;

/// Skipped frame limit of one `read_page` result.
pub const MAX_SKIPPED_FRAMES: usize = 64;

/// Validity of a pairing window, in seconds.
pub const PAIRING_WINDOW_SECS: u64 = 120;

/// Site rule limit of one sites policy.
pub const MAX_SITE_RULES: usize = 100;

/// Sensitive page pattern limit of one session.
pub const MAX_SESSION_SENSITIVE_PAGES: usize = 200;

/// Page pattern limit, in characters.
pub const MAX_PAGE_PATTERN_CHARS: usize = 512;

/// Page address limit, in characters.
pub const MAX_PAGE_URL_CHARS: usize = 2048;

/// Capability of an extension that supports the browse level.
pub const CAPABILITY_LEVEL_BROWSE: &str = "level.browse";

/// Capability of an extension that supports the act level.
pub const CAPABILITY_LEVEL_ACT: &str = "level.act";

/// Capability of an extension that works from screenshots.
pub const CAPABILITY_ACT_SCREENSHOTS: &str = "act.screenshots";

/// Prepared action validity limit, in milliseconds.
pub const MAX_PREPARE_TTL_MS: u32 = 600_000;

/// Upload limit, in bytes.
pub const MAX_UPLOAD_BYTES: u64 = 10 * 1024 * 1024;

/// Files in one upload.
pub const MAX_UPLOAD_FILES: usize = 10;

/// Presses of one chord.
pub const MAX_CHORD_REPEAT: u8 = 100;

pub(crate) const MAX_ACTION_TEXT_CHARS: usize = 65_536;
pub(crate) const MAX_OPTION_CHARS: usize = 512;
pub(crate) const MAX_OPTIONS: usize = 100;
pub(crate) const MAX_WAIT_TEXT_CHARS: usize = 512;
pub(crate) const MAX_WAIT_MS: u32 = 60_000;
pub(crate) const MAX_HOST_PATH_CHARS: usize = 4096;
pub(crate) const MAX_FRAME_ORIGINS: usize = 64;

/// Current protocol version.
pub const PROTOCOL_CURRENT: u32 = 1;

/// Previous protocol version.
pub const PROTOCOL_PREVIOUS: Option<u32> = None;

macro_rules! bridge_name {
    () => {
        "browser"
    };
}

/// Browser data directory name.
pub const BROWSER_SUBDIR: &str = "browser";

/// Native host directory name.
pub const HOST_SUBDIR: &str = "host";

/// Browser bridge name.
pub const BRIDGE_NAME: &str = bridge_name!();

/// Browser bridge lock directory name.
pub const BRIDGE_LOCK_SUBDIR: &str = concat!(bridge_name!(), "-bridge");

/// Native host binary name.
pub const HOST_BINARY: &str = "speedwave-browser-host";

#[cfg(test)]
mod tests {
    use super::PAIRING_WINDOW_SECS;

    const EXTENSION_PROTOCOL: &str = include_str!("../../../browser-extension/src/sw/protocol.ts");

    #[test]
    fn pairing_window_matches_the_extension_mirror() {
        assert!(
            EXTENSION_PROTOCOL.contains(&format!(
                "export const PAIRING_WINDOW_SECS = {PAIRING_WINDOW_SECS};"
            )),
            "browser-extension/src/sw/protocol.ts must export PAIRING_WINDOW_SECS = {PAIRING_WINDOW_SECS}"
        );
    }
}
