//! Policy of the Speedwave browser integration: the MCP tool catalogue, the session of added tabs and the access decision.

mod catalogue;
mod decide;
mod session;
mod teaching;

pub use catalogue::{tools_list, Tool};
pub use decide::{
    decide, list_tabs_output, read_page_output, Decision, Denial, READ_PAGE_MAX_CHARS,
};
pub use session::{Session, SessionTab};
pub use speedwave_browser_protocol::Level;
pub use teaching::{build_teaching_message, TeachingMessage, ADD_TAB_HINT};
