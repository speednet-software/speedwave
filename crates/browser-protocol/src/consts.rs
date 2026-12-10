/// Name of the native messaging host the extension connects to.
pub const NATIVE_HOST_NAME: &str = "dev.speedwave.browser";

/// Extension ids whose origin the native host manifest allows.
pub const ALLOWED_EXTENSION_IDS: &[&str] = &["idfhaokoogcmdgjaippibfcflfaoafda"];

/// Header that carries the browser bridge token from the native host.
pub const BRIDGE_AUTH_HEADER: &str = "x-speedwave-browser-authorization";

/// Largest frame Desktop sends to the extension, in bytes.
pub const MAX_FRAME_TO_EXTENSION: usize = 512 * 1024;

/// Largest frame the extension sends to Desktop, in bytes.
pub const MAX_FRAME_TO_DESKTOP: usize = 8 * 1024 * 1024;

/// Protocol version this build speaks.
pub const PROTOCOL_CURRENT: u32 = 1;

/// Older protocol version this build still speaks.
pub const PROTOCOL_PREVIOUS: Option<u32> = None;
