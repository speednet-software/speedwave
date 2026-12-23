//! Policy of the Speedwave browser integration.

mod approval;
mod catalogue;
mod consent;
mod decide;
mod policy;
mod result;
mod session;
mod settings;
mod teaching;
mod untrusted;
mod upload;

pub use approval::SiteWait;
pub use catalogue::{tools_list, Tool};
pub use consent::{
    ActionCheck, ActionVerdict, AnswerRefused, CallTime, ConsentAsk, ProjectConsents, Settlement,
    CALL_TIME,
};
pub use decide::{
    act_output, action_pending, action_unconfirmed, closed_tab_output, decide, failure,
    list_tabs_output, read_page_output, refusal_in, screenshot_access, tab_output,
    user_step_denial, Access, ActCall, Decision, Denial, PlannedAction, Reach, ScreenshotAccess,
};
pub use policy::{
    announced_level, announced_screenshots, OrganizationLimits, ProjectPolicy, SettingsLocks,
};
pub use result::{error_result, screenshot_result, success_result};
pub use session::{Arrival, Navigation, Session, SessionTab};
pub use settings::{
    read_only_cause, BrowserLevel, BrowserSettings, ConsentMode, InvalidSettings, ReadOnlyCause,
    SensitivePage, ShortenedSite, SiteRule,
};
pub use speedwave_browser_protocol::SitesMode;
pub use untrusted::ContentNonce;
pub use upload::{
    check_resolved, check_staging, upload_action, upload_total, FileFacts, ProjectFile,
    UploadRefusal,
};
