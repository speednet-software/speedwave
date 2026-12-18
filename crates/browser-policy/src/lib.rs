//! Policy of the Speedwave browser integration.

mod catalogue;
mod consent;
mod decide;
mod policy;
mod result;
mod session;
mod settings;
mod teaching;

pub use catalogue::{tools_list, Tool};
pub use consent::{
    ActionCheck, ActionVerdict, AnswerRefused, ConsentAsk, ConsentSource, ProjectConsents,
    ToolCaller,
};
pub use decide::{
    closed_tab_output, decide, failure, list_tabs_output, read_page_output, screenshot_access,
    tab_output, Access, Decision, Denial, Reach, ScreenshotAccess,
};
pub use policy::{OrganizationLimits, ProjectPolicy};
pub use result::{error_result, screenshot_result, success_result};
pub use session::{Arrival, Navigation, Session, SessionTab};
pub use settings::{
    effective_level, read_only_cause, BrowserLevel, BrowserSettings, ConsentMode, InvalidSettings,
    ReadOnlyCause, SensitivePage, SiteRule,
};
pub use speedwave_browser_protocol::SitesMode;
