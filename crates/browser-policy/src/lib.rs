//! Policy of the Speedwave browser integration.

mod catalogue;
mod decide;
mod result;
mod session;
mod settings;
mod teaching;

pub use catalogue::{tools_list, Tool};
pub use decide::{decide, failure, list_tabs_output, read_page_output, Decision, Denial, Reach};
pub use result::{error_result, success_result};
pub use session::{Navigation, Session, SessionTab};
pub use settings::{
    effective_level, read_only_cause, BrowserLevel, BrowserSettings, InvalidSettings,
    ReadOnlyCause, SiteRule, SitesMode,
};
