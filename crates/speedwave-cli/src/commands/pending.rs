use speedwave_runtime::api::settings;

use crate::plan_render::render_plan;
use crate::redact_err;

pub(super) fn print_pending(project: &str) {
    match settings::plan(project) {
        Ok(plan) => out!("{}", render_plan(&plan)),
        Err(error) => err!(
            "Could not compute the pending changes: {}",
            redact_err(&error)
        ),
    }
}
