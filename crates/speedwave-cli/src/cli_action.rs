#[derive(Debug, PartialEq)]
pub(crate) enum CliAction {
    PluginInstall(String),
    PluginList,
    PluginRemove(String),
    PluginEnable {
        service_id: String,
        project: String,
    },
    PluginDisable {
        service_id: String,
        project: String,
    },
    PluginCredentialSet {
        project: String,
        slug: String,
        field: String,
    },
    Check,
    Init(Option<String>),
    Login(Option<String>),
    Logout(Option<String>),
    SelfUpdate,
    Update(Option<String>),
    Run {
        project: Option<String>,
        resume: Option<String>,
        harness: Option<String>,
        model: Option<String>,
    },
    DefaultShow(Option<String>),
    DefaultSet {
        project: Option<String>,
        harness: String,
        model: String,
    },
    DefaultList(Option<String>),
    SettingsGet {
        scope: Scope,
        path: Option<String>,
        json: bool,
    },
    SettingsSet {
        scope: Scope,
        path: String,
        value: SettingInput,
    },
    SettingsUnset {
        scope: Scope,
        path: String,
    },
    SettingsSchema(SchemaKind),
    SecretSet {
        project: String,
        service: String,
        field: String,
    },
    SecretDelete {
        project: String,
        service: String,
        field: String,
    },
    Apply {
        project: String,
        dry_run: bool,
        yes: bool,
        json: bool,
    },
    IntegrationLogin {
        project: String,
        service: String,
        client_id: Option<String>,
        tenant_id: Option<String>,
    },
    IntegrationLogout {
        project: String,
        service: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Scope {
    Project(String),
    Machine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingInput {
    Argument(String),
    Stdin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchemaKind {
    Project,
    Machine,
    Managed,
}

impl CliAction {
    pub(crate) fn explicit_project(&self) -> Option<&str> {
        match self {
            CliAction::Run { project, .. }
            | CliAction::Login(project)
            | CliAction::Logout(project)
            | CliAction::Update(project)
            | CliAction::DefaultShow(project)
            | CliAction::DefaultList(project)
            | CliAction::DefaultSet { project, .. } => project.as_deref(),
            CliAction::PluginEnable { project, .. }
            | CliAction::PluginDisable { project, .. }
            | CliAction::PluginCredentialSet { project, .. }
            | CliAction::SecretSet { project, .. }
            | CliAction::SecretDelete { project, .. }
            | CliAction::Apply { project, .. }
            | CliAction::IntegrationLogin { project, .. }
            | CliAction::IntegrationLogout { project, .. } => Some(project),
            CliAction::SettingsGet { scope, .. }
            | CliAction::SettingsSet { scope, .. }
            | CliAction::SettingsUnset { scope, .. } => scope.project(),
            CliAction::PluginInstall(_)
            | CliAction::PluginList
            | CliAction::PluginRemove(_)
            | CliAction::Check
            | CliAction::Init(_)
            | CliAction::SelfUpdate
            | CliAction::SettingsSchema(_) => None,
        }
    }
}

impl Scope {
    fn project(&self) -> Option<&str> {
        match self {
            Scope::Project(project) => Some(project),
            Scope::Machine => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_project_is_the_project_the_user_named() {
        let named = [
            CliAction::Run {
                project: Some("p".to_string()),
                resume: None,
                harness: None,
                model: None,
            },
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
            CliAction::SettingsGet {
                scope: Scope::Project("p".to_string()),
                path: None,
                json: false,
            },
            CliAction::SettingsSet {
                scope: Scope::Project("p".to_string()),
                path: "a".to_string(),
                value: SettingInput::Stdin,
            },
            CliAction::SettingsUnset {
                scope: Scope::Project("p".to_string()),
                path: "a".to_string(),
            },
            CliAction::SecretSet {
                project: "p".to_string(),
                service: "s".to_string(),
                field: "f".to_string(),
            },
            CliAction::SecretDelete {
                project: "p".to_string(),
                service: "s".to_string(),
                field: "f".to_string(),
            },
            CliAction::PluginCredentialSet {
                project: "p".to_string(),
                slug: "glpi".to_string(),
                field: "client_id".to_string(),
            },
            CliAction::Apply {
                project: "p".to_string(),
                dry_run: false,
                yes: false,
                json: false,
            },
            CliAction::IntegrationLogin {
                project: "p".to_string(),
                service: "slack".to_string(),
                client_id: None,
                tenant_id: None,
            },
            CliAction::IntegrationLogout {
                project: "p".to_string(),
                service: "slack".to_string(),
            },
            CliAction::DefaultShow(Some("p".to_string())),
            CliAction::DefaultList(Some("p".to_string())),
            CliAction::DefaultSet {
                project: Some("p".to_string()),
                harness: "claude-code".to_string(),
                model: "opus".to_string(),
            },
        ];
        assert!(named.iter().all(|a| a.explicit_project() == Some("p")));
    }

    #[test]
    fn explicit_project_is_none_without_a_named_project() {
        let unnamed = [
            CliAction::Run {
                project: None,
                resume: None,
                harness: None,
                model: None,
            },
            CliAction::Login(None),
            CliAction::DefaultShow(None),
            CliAction::DefaultList(None),
            CliAction::DefaultSet {
                project: None,
                harness: "claude-code".to_string(),
                model: "opus".to_string(),
            },
            CliAction::Check,
            CliAction::Init(Some("name".to_string())),
            CliAction::SelfUpdate,
            CliAction::PluginList,
            CliAction::SettingsSchema(SchemaKind::Managed),
            CliAction::SettingsUnset {
                scope: Scope::Machine,
                path: "default_project".to_string(),
            },
        ];
        assert!(unnamed.iter().all(|a| a.explicit_project().is_none()));
    }
}
