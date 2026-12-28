#[derive(Debug, PartialEq)]
pub(crate) enum CliAction {
    PluginInstall(String),
    PluginList,
    PluginRemove(String),
    PluginEnable { service_id: String, project: String },
    PluginDisable { service_id: String, project: String },
    Check,
    Init(Option<String>),
    Login(Option<String>),
    Logout(Option<String>),
    SelfUpdate,
    Update(Option<String>),
    Run(Option<String>),
}

impl CliAction {
    pub(crate) fn explicit_project(&self) -> Option<&str> {
        match self {
            CliAction::Run(project)
            | CliAction::Login(project)
            | CliAction::Logout(project)
            | CliAction::Update(project) => project.as_deref(),
            CliAction::PluginEnable { project, .. } | CliAction::PluginDisable { project, .. } => {
                Some(project)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_project_is_the_project_the_user_named() {
        let named = [
            CliAction::Run(Some("p".to_string())),
            CliAction::Login(Some("p".to_string())),
            CliAction::Logout(Some("p".to_string())),
            CliAction::Update(Some("p".to_string())),
            CliAction::PluginEnable {
                service_id: "svc".to_string(),
                project: "p".to_string(),
            },
            CliAction::PluginDisable {
                service_id: "svc".to_string(),
                project: "p".to_string(),
            },
        ];
        assert!(named.iter().all(|a| a.explicit_project() == Some("p")));
    }

    #[test]
    fn explicit_project_is_none_without_a_named_project() {
        let unnamed = [
            CliAction::Run(None),
            CliAction::Login(None),
            CliAction::Check,
            CliAction::Init(Some("name".to_string())),
            CliAction::SelfUpdate,
            CliAction::PluginList,
        ];
        assert!(unnamed.iter().all(|a| a.explicit_project().is_none()));
    }
}
