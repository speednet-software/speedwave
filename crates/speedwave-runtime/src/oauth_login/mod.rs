mod credentials;
mod device_code;
mod disconnect;
mod github;
mod login_relay;
mod loopback;
mod plugin;
mod sharepoint;
mod slack;
mod slack_features;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub(crate) use credentials::save_credential_file;
pub use disconnect::{
    disable_disconnected_service, disconnect_plugin, disconnect_service,
    remove_credential_file_guarded,
};
pub use github::GithubLogin;
pub use login_relay::{relay_login_callback, RelayControls, RelayNotice};
pub use plugin::{PluginLogin, PreparedPluginLogin};
pub use sharepoint::{stored_app_ids, PreparedSharepointLogin, SharepointLogin};
pub use slack::{PreparedSlackLogin, SlackLogin};
pub use slack_features::{feature_statuses_in, SlackFeatureStatus};

/// Provider id of the Microsoft OAuth state.
pub const MICROSOFT_PROVIDER_ID: &str = "microsoft";

/// Provider id of the Slack OAuth state.
pub const SLACK_PROVIDER_ID: &str = "slack";

/// The code and address a person uses to approve a device code sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    /// Code to type on the provider page.
    pub user_code: String,
    /// Provider page where the code is typed.
    pub verification_uri: String,
    /// Seconds until the code stops working.
    pub expires_in: u64,
}

/// What a browser sign-in reports while it waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginProgress {
    /// The browser has to open the authorize address and come back to the redirect address.
    AwaitingRedirect {
        /// Address that starts the authorization.
        authorize_url: String,
        /// Address the browser is sent back to.
        redirect_uri: String,
    },
    /// The authorization code arrived and is being exchanged for tokens.
    Exchanging,
    /// A pasted address was not used; the sign-in keeps waiting.
    PastedAddressRejected(String),
}

/// How a sign-in ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginEnd {
    /// The tokens are stored; the warning says what could not be finished.
    Done {
        /// Follow-up step that failed after the tokens were stored.
        warning: Option<String>,
    },
    /// The sign-in was cancelled.
    Cancelled,
    /// The device code expired.
    Expired(String),
    /// The sign-in failed with this reason.
    Failed(String),
}

/// What a browser sign-in does when its redirect port is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyPort {
    /// Fail the sign-in.
    Fail,
    /// Wait for a pasted callback address only.
    PasteOnly,
}

/// The controls of a running browser sign-in.
pub struct LoginRun<'a> {
    /// Cancels the sign-in.
    pub cancel: &'a CancellationToken,
    /// Callback addresses pasted by the person.
    pub paste: Option<mpsc::Receiver<String>>,
    /// Receives the progress of the sign-in.
    pub progress: &'a (dyn Fn(LoginProgress) + Send + Sync),
}
