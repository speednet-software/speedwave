use speedwave_runtime::api::settings::{self, MachineSettings, ProjectSettings};

pub(crate) fn edit_project<T>(
    project: &str,
    edit: impl FnOnce(&mut ProjectSettings) -> Result<T, String>,
) -> Result<T, String> {
    edit_project_in(speedwave_runtime::api::consts::data_dir(), project, edit)
}

pub(crate) fn edit_project_in<T>(
    data_dir: &std::path::Path,
    project: &str,
    edit: impl FnOnce(&mut ProjectSettings) -> Result<T, String>,
) -> Result<T, String> {
    let mut outcome = None;
    settings::update_in(data_dir, project, |stored| {
        outcome = Some(committed(stored, edit))
    })
    .map_err(|e| e.to_string())?;
    outcome.unwrap_or_else(|| Err("the settings edit did not run".to_string()))
}

pub(crate) fn edit_machine<T>(
    edit: impl FnOnce(&mut MachineSettings) -> Result<T, String>,
) -> Result<T, String> {
    let mut outcome = None;
    settings::update_machine(|stored| outcome = Some(committed(stored, edit)))
        .map_err(|e| e.to_string())?;
    outcome.unwrap_or_else(|| Err("the settings edit did not run".to_string()))
}

fn committed<S: Clone, T>(
    stored: &mut S,
    edit: impl FnOnce(&mut S) -> Result<T, String>,
) -> Result<T, String> {
    let mut draft = stored.clone();
    let outcome = edit(&mut draft);
    if outcome.is_ok() {
        *stored = draft;
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_edit_leaves_the_stored_settings_as_they_were() {
        let mut stored = ProjectSettings::default();
        let outcome: Result<(), String> = committed(&mut stored, |draft| {
            draft.read_only = true;
            Err("refused".to_string())
        });
        assert_eq!(outcome, Err("refused".to_string()));
        assert!(!stored.read_only);
    }

    #[test]
    fn a_successful_edit_is_kept_and_its_value_returned() {
        let mut stored = ProjectSettings::default();
        let outcome = committed(&mut stored, |draft| {
            draft.read_only = true;
            Ok(7)
        });
        assert_eq!(outcome, Ok(7));
        assert!(stored.read_only);
    }
}
