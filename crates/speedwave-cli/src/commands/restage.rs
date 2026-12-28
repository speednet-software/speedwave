use speedwave_runtime::api::runtime::{project_stack_runs, LockedRuntime};

pub(super) fn stage_secrets(project: &str, runtime: Option<&LockedRuntime>) -> anyhow::Result<()> {
    match runtime.filter(|runtime| project_stack_runs(runtime, project)) {
        Some(runtime) => runtime.stage_project_secrets(project),
        None => Ok(()),
    }
}
