//! Policy of the Speedwave browser integration.

mod catalogue;
mod consent;
mod decide;
mod policy;
mod result;
mod session;
mod settings;
mod teaching;
mod upload;

pub use catalogue::{tools_list, Tool};
pub use consent::{
    ActionCheck, ActionVerdict, AnswerRefused, ConsentAsk, ConsentSource, ProjectConsents,
    Settlement, ToolCaller, ANSWER_WAIT,
};
pub use decide::{
    act_output, action_pending, closed_tab_output, decide, failure, list_tabs_output,
    read_page_output, screenshot_access, tab_output, user_step_denial, Access, ActCall, Decision,
    Denial, PlannedAction, Reach, ScreenshotAccess,
};
pub use policy::{announced_level, OrganizationLimits, ProjectPolicy};
pub use result::{error_result, screenshot_result, success_result};
pub use session::{Arrival, Navigation, Session, SessionTab};
pub use settings::{
    read_only_cause, BrowserLevel, BrowserSettings, ConsentMode, InvalidSettings, ReadOnlyCause,
    SensitivePage, SiteRule,
};
pub use speedwave_browser_protocol::SitesMode;
pub use upload::{check_resolved, upload_action, FileFacts, ProjectFile, UploadRefusal};
