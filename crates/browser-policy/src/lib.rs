//! Policy of the Speedwave browser integration.

mod catalogue;
mod decide;
mod result;
mod session;
mod teaching;

pub use catalogue::{tools_list, Tool};
pub use decide::{
    decide, failure, list_tabs_output, read_page_output, screenshot_access, Decision, Denial,
    ScreenshotAccess,
};
pub use result::{error_result, screenshot_result, success_result};
pub use session::{Session, SessionTab};
