use speedwave_runtime::api::settings::{ApplyError, SettingsError};

const FAILURE: u8 = 1;
const USAGE: u8 = 2;
const LOCKED: u8 = 3;
const PLAN_CHANGED: u8 = 4;

#[derive(Debug)]
pub(crate) struct UsageError(String);

impl UsageError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

pub(crate) fn exit_code(error: &anyhow::Error) -> u8 {
    match (
        error.downcast_ref::<UsageError>(),
        error.downcast_ref::<SettingsError>(),
        error.downcast_ref::<ApplyError>(),
    ) {
        (Some(_), _, _) => USAGE,
        (_, Some(SettingsError::Locked { .. }), _) => LOCKED,
        (_, _, Some(ApplyError::PlanChanged | ApplyError::PlanChangedByBuild)) => PLAN_CHANGED,
        _ => FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked() -> SettingsError {
        SettingsError::Locked {
            field: "read_only".to_string(),
        }
    }

    #[test]
    fn a_usage_error_exits_with_2() {
        let error = anyhow::Error::new(UsageError::new("pass --yes"));
        assert_eq!(exit_code(&error), 2);
    }

    #[test]
    fn a_field_locked_by_the_organization_exits_with_3() {
        assert_eq!(exit_code(&anyhow::Error::new(locked())), 3);
    }

    #[test]
    fn a_changed_plan_exits_with_4() {
        assert_eq!(exit_code(&anyhow::Error::new(ApplyError::PlanChanged)), 4);
        assert_eq!(
            exit_code(&anyhow::Error::new(ApplyError::PlanChangedByBuild)),
            4
        );
    }

    #[test]
    fn any_other_error_exits_with_1() {
        assert_eq!(exit_code(&anyhow::anyhow!("boom")), 1);
        let other = SettingsError::UnknownProject("p".to_string());
        assert_eq!(exit_code(&anyhow::Error::new(other)), 1);
        let apply = ApplyError::Prepare(anyhow::anyhow!("boom"));
        assert_eq!(exit_code(&anyhow::Error::new(apply)), 1);
    }

    #[test]
    fn a_context_around_the_error_does_not_hide_it() {
        let locked_in_context = anyhow::Error::new(locked()).context("could not save");
        assert_eq!(exit_code(&locked_in_context), 3);
        let changed = anyhow::Error::new(ApplyError::PlanChanged).context("the plan changed");
        assert_eq!(exit_code(&changed), 4);
    }

    #[test]
    fn the_usage_error_prints_its_message() {
        assert_eq!(UsageError::new("pass --yes").to_string(), "pass --yes");
    }
}
