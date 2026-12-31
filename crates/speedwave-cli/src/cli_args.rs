use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::cli_action::{CliAction, SchemaKind, Scope, SettingInput};

const AFTER_HELP: &str = "\
Without a command:
  speedwave [--project <p>]  Start the default pair (harness and model) for the default project (or <p>)
  speedwave [--harness <h>] [--model <m>[@<c>]]
                             Start another pair once; the default pair stays as it is
                             (<c> picks a configuration, `speedwave default list` shows the pairs)

The default project is the one marked as default in Speedwave Desktop; `--project <p>`
overrides it. The working directory does not select the project.

Most commands require Speedwave Desktop to be running.

Exit codes:
  0  success
  1  error
  2  usage error, or a startup refusal before the command runs (plugin verification failed, organization policy error)
  3  field locked by the organization (MDM)
  4  the plan changed before apply

Full documentation: https://speedwave.dev/docs";

pub(crate) fn parse_or_exit() -> CliAction {
    parse_from(std::env::args_os()).unwrap_or_else(|error| match diagnostic(&error) {
        Some(text) => {
            err!("{text}");
            std::process::exit(error.exit_code())
        }
        None => error.exit(),
    })
}

fn parse_from<I, T>(args: I) -> Result<CliAction, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    Cli::try_parse_from(args).map(CliAction::from)
}

fn diagnostic(error: &clap::Error) -> Option<String> {
    error.use_stderr().then(|| error.render().to_string())
}

#[derive(Parser)]
#[command(
    name = "speedwave",
    version = env!("SPEEDWAVE_VERSION"),
    about = "Run a coding agent harness in a hardened container per project",
    after_help = AFTER_HELP,
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    project: Option<String>,
    #[arg(
        long,
        value_name = "SESSION_ID",
        value_parser = session_id,
        help = "Continue the conversation with this session id"
    )]
    resume: Option<String>,
    #[arg(
        long,
        value_name = "HARNESS",
        value_parser = NonEmptyStringValueParser::new(),
        help = "Start this harness once; the default pair stays as it is"
    )]
    harness: Option<String>,
    #[arg(
        long,
        value_name = "MODEL",
        value_parser = NonEmptyStringValueParser::new(),
        help = "Start this model once, MODEL or MODEL@CONFIGURATION; the default pair stays as it is"
    )]
    model: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

fn session_id(value: &str) -> Result<String, String> {
    if !speedwave_runtime::api::session::is_session_id(value) {
        return Err("expected a session id (a lowercase UUID)".to_string());
    }
    Ok(value.to_string())
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Run security and OS prerequisite checks")]
    Check,
    #[command(about = "Register the current directory as a project")]
    Init { name: Option<String> },
    #[command(about = "Run Anthropic OAuth login")]
    Login(OptionalProject),
    #[command(about = "Delete Claude Code credentials for the project")]
    Logout(OptionalProject),
    #[command(about = "Show, change and list the default harness and model of the project")]
    Default(DefaultArgs),
    #[command(about = "Rebuild container images for the default project (or <p>)")]
    Update(OptionalProject),
    #[command(about = "Download the latest speedwave CLI binary")]
    SelfUpdate,
    #[command(about = "Install, list, remove, enable and disable plugins")]
    #[command(subcommand)]
    Plugin(PluginCommand),
    #[command(about = "Read and change settings")]
    #[command(subcommand)]
    Settings(SettingsCommand),
    #[command(about = "Store and delete integration secrets")]
    #[command(subcommand)]
    Secret(SecretCommand),
    #[command(about = "Sign in to and out of integrations")]
    #[command(subcommand)]
    Integration(IntegrationCommand),
    #[command(about = "Apply the pending settings to the running containers")]
    Apply {
        #[command(flatten)]
        project: RequiredProject,
        #[arg(long, help = "Show the plan and stop")]
        dry_run: bool,
        #[arg(long, help = "Apply without asking")]
        yes: bool,
        #[arg(long, help = "Print JSON")]
        json: bool,
    },
}

#[derive(Args)]
struct OptionalProject {
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    project: Option<String>,
}

#[derive(Args)]
struct DefaultArgs {
    #[arg(
        long,
        value_name = "PROJECT",
        value_parser = NonEmptyStringValueParser::new(),
        global = true
    )]
    project: Option<String>,
    #[command(subcommand)]
    command: Option<DefaultCommand>,
}

#[derive(Subcommand)]
enum DefaultCommand {
    #[command(
        about = "Make a harness and a model the default of the project",
        after_help = "MODEL is a model name, or MODEL@CONFIGURATION when several configurations offer it. `speedwave default list` prints what can be set."
    )]
    Set {
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        harness: String,
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        model: String,
    },
    #[command(about = "List the harness and model pairs the project can start")]
    List,
}

#[derive(Args)]
struct RequiredProject {
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    project: String,
}

#[derive(Subcommand)]
enum PluginCommand {
    #[command(about = "Install a plugin from a signed ZIP")]
    Install { zip: String },
    #[command(about = "List installed plugins")]
    List,
    #[command(about = "Uninstall a plugin")]
    Remove { slug: String },
    #[command(about = "Enable a plugin for a project")]
    Enable {
        service_id: String,
        #[command(flatten)]
        project: RequiredProject,
    },
    #[command(about = "Disable a plugin for a project")]
    Disable {
        service_id: String,
        #[command(flatten)]
        project: RequiredProject,
    },
    #[command(about = "Manage the credentials of an installed plugin")]
    Credential {
        #[command(subcommand)]
        command: CredentialCommand,
    },
}

#[derive(Subcommand)]
enum CredentialCommand {
    #[command(about = "Store a plugin credential read from stdin or a hidden prompt")]
    Set {
        #[command(flatten)]
        project: RequiredProject,
        slug: String,
        field: String,
    },
}

#[derive(Args)]
#[group(required = true, multiple = false)]
struct ScopeArgs {
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    project: Option<String>,
    #[arg(long)]
    machine: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum SchemaArg {
    Project,
    Machine,
    Managed,
}

#[derive(Subcommand)]
enum SettingsCommand {
    #[command(about = "Print the effective settings, or the value at a dotted path")]
    Get {
        #[command(flatten)]
        scope: ScopeArgs,
        path: Option<String>,
        #[arg(long, help = "Print JSON with the locked paths")]
        json: bool,
    },
    #[command(about = "Set the value at a dotted path (JSON, or text when it is not JSON)")]
    Set {
        #[command(flatten)]
        scope: ScopeArgs,
        path: String,
        #[arg(
            allow_hyphen_values = true,
            conflicts_with = "stdin",
            required_unless_present = "stdin"
        )]
        value: Option<String>,
        #[arg(
            long,
            help = "Read the value from stdin, keeps it out of the shell history"
        )]
        stdin: bool,
    },
    #[command(about = "Remove the value at a dotted path, the default applies again")]
    Unset {
        #[command(flatten)]
        scope: ScopeArgs,
        path: String,
    },
    #[command(about = "Print the JSON schema of a settings file")]
    Schema {
        #[arg(value_enum, default_value_t = SchemaArg::Project)]
        kind: SchemaArg,
    },
}

#[derive(Subcommand)]
enum SecretCommand {
    #[command(about = "Store a secret read from stdin or a hidden prompt")]
    Set {
        #[command(flatten)]
        project: RequiredProject,
        service: String,
        field: String,
    },
    #[command(about = "Delete a secret")]
    Delete {
        #[command(flatten)]
        project: RequiredProject,
        service: String,
        field: String,
    },
}

#[derive(Subcommand)]
enum IntegrationCommand {
    #[command(
        about = "Sign in to slack, sharepoint, github or a plugin",
        after_help = "Slack and plugins open a browser; the address is always printed, and the address the browser returns to can be pasted here when the browser is on another computer. SharePoint and GitHub print a code to enter on the provider page."
    )]
    Login {
        #[command(flatten)]
        project: RequiredProject,
        #[arg(help = "slack, sharepoint, github or a plugin id")]
        service: String,
        #[arg(
            long,
            value_name = "UUID",
            value_parser = NonEmptyStringValueParser::new(),
            help = "SharePoint application (client) id; defaults to the one of the last sign-in"
        )]
        client_id: Option<String>,
        #[arg(
            long,
            value_name = "TENANT",
            value_parser = NonEmptyStringValueParser::new(),
            help = "SharePoint tenant id; defaults to the one of the last sign-in"
        )]
        tenant_id: Option<String>,
    },
    #[command(about = "Remove the sign-in of slack, sharepoint, github or a plugin")]
    Logout {
        #[command(flatten)]
        project: RequiredProject,
        #[arg(help = "slack, sharepoint, github or a plugin id")]
        service: String,
    },
}

impl From<Cli> for CliAction {
    fn from(cli: Cli) -> Self {
        match cli.command {
            None => CliAction::Run {
                project: cli.project,
                resume: cli.resume,
                harness: cli.harness,
                model: cli.model,
            },
            Some(command) => command.into(),
        }
    }
}

impl From<Command> for CliAction {
    fn from(command: Command) -> Self {
        match command {
            Command::Check => CliAction::Check,
            Command::Init { name } => CliAction::Init(name),
            Command::Login(arg) => CliAction::Login(arg.project),
            Command::Logout(arg) => CliAction::Logout(arg.project),
            Command::Default(args) => args.into(),
            Command::Update(arg) => CliAction::Update(arg.project),
            Command::SelfUpdate => CliAction::SelfUpdate,
            Command::Plugin(plugin) => plugin.into(),
            Command::Settings(settings) => settings.into(),
            Command::Secret(secret) => secret.into(),
            Command::Integration(integration) => integration.into(),
            Command::Apply {
                project,
                dry_run,
                yes,
                json,
            } => CliAction::Apply {
                project: project.project,
                dry_run,
                yes,
                json,
            },
        }
    }
}

impl From<DefaultArgs> for CliAction {
    fn from(args: DefaultArgs) -> Self {
        let project = args.project;
        match args.command {
            None => CliAction::DefaultShow(project),
            Some(DefaultCommand::List) => CliAction::DefaultList(project),
            Some(DefaultCommand::Set { harness, model }) => CliAction::DefaultSet {
                project,
                harness,
                model,
            },
        }
    }
}

impl From<PluginCommand> for CliAction {
    fn from(command: PluginCommand) -> Self {
        match command {
            PluginCommand::Install { zip } => CliAction::PluginInstall(zip),
            PluginCommand::List => CliAction::PluginList,
            PluginCommand::Remove { slug } => CliAction::PluginRemove(slug),
            PluginCommand::Enable {
                service_id,
                project,
            } => CliAction::PluginEnable {
                service_id,
                project: project.project,
            },
            PluginCommand::Disable {
                service_id,
                project,
            } => CliAction::PluginDisable {
                service_id,
                project: project.project,
            },
            PluginCommand::Credential {
                command:
                    CredentialCommand::Set {
                        project,
                        slug,
                        field,
                    },
            } => CliAction::PluginCredentialSet {
                project: project.project,
                slug,
                field,
            },
        }
    }
}

impl From<SettingsCommand> for CliAction {
    fn from(command: SettingsCommand) -> Self {
        match command {
            SettingsCommand::Get { scope, path, json } => CliAction::SettingsGet {
                scope: scope.into(),
                path,
                json,
            },
            SettingsCommand::Set {
                scope,
                path,
                value,
                stdin: _,
            } => CliAction::SettingsSet {
                scope: scope.into(),
                path,
                value: value.map_or(SettingInput::Stdin, SettingInput::Argument),
            },
            SettingsCommand::Unset { scope, path } => CliAction::SettingsUnset {
                scope: scope.into(),
                path,
            },
            SettingsCommand::Schema { kind } => CliAction::SettingsSchema(kind.into()),
        }
    }
}

impl From<ScopeArgs> for Scope {
    fn from(args: ScopeArgs) -> Self {
        match args.project {
            Some(project) => Scope::Project(project),
            None => Scope::Machine,
        }
    }
}

impl From<SchemaArg> for SchemaKind {
    fn from(arg: SchemaArg) -> Self {
        match arg {
            SchemaArg::Project => SchemaKind::Project,
            SchemaArg::Machine => SchemaKind::Machine,
            SchemaArg::Managed => SchemaKind::Managed,
        }
    }
}

impl From<IntegrationCommand> for CliAction {
    fn from(command: IntegrationCommand) -> Self {
        match command {
            IntegrationCommand::Login {
                project,
                service,
                client_id,
                tenant_id,
            } => CliAction::IntegrationLogin {
                project: project.project,
                service,
                client_id,
                tenant_id,
            },
            IntegrationCommand::Logout { project, service } => CliAction::IntegrationLogout {
                project: project.project,
                service,
            },
        }
    }
}

impl From<SecretCommand> for CliAction {
    fn from(command: SecretCommand) -> Self {
        match command {
            SecretCommand::Set {
                project,
                service,
                field,
            } => CliAction::SecretSet {
                project: project.project,
                service,
                field,
            },
            SecretCommand::Delete {
                project,
                service,
                field,
            } => CliAction::SecretDelete {
                project: project.project,
                service,
                field,
            },
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;

    fn parse(parts: &[&str]) -> CliAction {
        parse_from(parts).unwrap()
    }

    fn parse_error(parts: &[&str]) -> clap::Error {
        parse_from(parts).unwrap_err()
    }

    fn some(name: &str) -> Option<String> {
        Some(name.to_string())
    }

    fn run(project: Option<String>, resume: Option<String>) -> CliAction {
        CliAction::Run {
            project,
            resume,
            harness: None,
            model: None,
        }
    }

    fn run_pair(harness: Option<&str>, model: Option<&str>) -> CliAction {
        CliAction::Run {
            project: None,
            resume: None,
            harness: harness.map(str::to_string),
            model: model.map(str::to_string),
        }
    }

    #[test]
    fn no_arguments_start_the_session() {
        assert_eq!(parse(&["speedwave"]), run(None, None));
    }

    #[test]
    fn project_flag_starts_the_session_for_that_project() {
        assert_eq!(
            parse(&["speedwave", "--project", "beta"]),
            run(some("beta"), None)
        );
        assert_eq!(
            parse(&["speedwave", "--project=acme"]),
            run(some("acme"), None)
        );
    }

    #[test]
    fn resume_flag_takes_a_session_id_with_or_without_a_project() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(parse(&["speedwave", "--resume", id]), run(None, some(id)));
        assert_eq!(
            parse(&["speedwave", "--project", "acme", &format!("--resume={id}")]),
            run(some("acme"), some(id))
        );
    }

    #[test]
    fn resume_flag_with_a_missing_or_invalid_id_is_a_usage_error() {
        for parts in [
            &["speedwave", "--resume"][..],
            &["speedwave", "--resume="],
            &["speedwave", "--resume", "not-a-uuid"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn harness_and_model_flags_start_another_pair() {
        assert_eq!(
            parse(&["speedwave", "--harness", "codex", "--model", "gpt-5.5"]),
            run_pair(Some("codex"), Some("gpt-5.5"))
        );
        assert_eq!(
            parse(&["speedwave", "--model=opus@anthropic"]),
            run_pair(None, Some("opus@anthropic"))
        );
        assert_eq!(
            parse(&["speedwave", "--harness=claude-code"]),
            run_pair(Some("claude-code"), None)
        );
    }

    #[test]
    fn harness_and_model_flags_combine_with_a_project_and_a_resume() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(
            parse(&[
                "speedwave",
                "--project",
                "acme",
                "--model",
                "opus",
                "--resume",
                id
            ]),
            CliAction::Run {
                project: some("acme"),
                resume: some(id),
                harness: None,
                model: some("opus"),
            }
        );
    }

    #[test]
    fn harness_and_model_flags_with_a_missing_or_empty_value_are_usage_errors() {
        for parts in [
            &["speedwave", "--harness"][..],
            &["speedwave", "--harness="],
            &["speedwave", "--model"],
            &["speedwave", "--model="],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn harness_and_model_flags_are_not_flags_of_the_subcommands() {
        for parts in [
            &["speedwave", "login", "--model", "opus"][..],
            &["speedwave", "--harness", "codex", "login"],
            &["speedwave", "default", "--harness", "codex"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn default_shows_sets_and_lists_the_pair_with_either_project_form() {
        assert_eq!(
            parse(&["speedwave", "default"]),
            CliAction::DefaultShow(None)
        );
        assert_eq!(
            parse(&["speedwave", "default", "--project", "acme"]),
            CliAction::DefaultShow(some("acme"))
        );
        assert_eq!(
            parse(&["speedwave", "default", "list"]),
            CliAction::DefaultList(None)
        );
        assert_eq!(
            parse(&["speedwave", "default", "list", "--project=acme"]),
            CliAction::DefaultList(some("acme"))
        );
        assert_eq!(
            parse(&["speedwave", "default", "--project", "acme", "list"]),
            CliAction::DefaultList(some("acme"))
        );
        let set = |project: Option<&str>| CliAction::DefaultSet {
            project: project.map(str::to_string),
            harness: "claude-code".to_string(),
            model: "opus@anthropic".to_string(),
        };
        assert_eq!(
            parse(&[
                "speedwave",
                "default",
                "set",
                "claude-code",
                "opus@anthropic"
            ]),
            set(None)
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "default",
                "set",
                "claude-code",
                "opus@anthropic",
                "--project",
                "acme"
            ]),
            set(Some("acme"))
        );
    }

    #[test]
    fn default_with_missing_empty_or_extra_arguments_is_a_usage_error() {
        for parts in [
            &["speedwave", "default", "set"][..],
            &["speedwave", "default", "set", "claude-code"],
            &["speedwave", "default", "set", "", "opus"],
            &["speedwave", "default", "set", "claude-code", ""],
            &["speedwave", "default", "set", "a", "b", "c"],
            &["speedwave", "default", "list", "junk"],
            &["speedwave", "default", "junk"],
            &[
                "speedwave",
                "default",
                "--resume",
                "550e8400-e29b-41d4-a716-446655440000",
            ],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn resume_flag_is_not_a_flag_of_the_subcommands() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        for parts in [
            &["speedwave", "login", "--resume", id][..],
            &["speedwave", "--resume", id, "login"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn project_flag_without_a_value_or_with_an_empty_one_is_a_usage_error() {
        for parts in [
            &["speedwave", "--project"][..],
            &["speedwave", "--project="],
            &["speedwave", "login", "--project"],
            &["speedwave", "login", "--project="],
            &["speedwave", "plugin", "enable", "slack", "--project="],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn project_flag_before_a_subcommand_is_a_usage_error() {
        let error = parse_error(&["speedwave", "--project", "acme", "login"]);
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn check_init_and_self_update_parse() {
        assert_eq!(parse(&["speedwave", "check"]), CliAction::Check);
        assert_eq!(parse(&["speedwave", "init"]), CliAction::Init(None));
        assert_eq!(
            parse(&["speedwave", "init", "my-name"]),
            CliAction::Init(some("my-name"))
        );
        assert_eq!(parse(&["speedwave", "self-update"]), CliAction::SelfUpdate);
    }

    #[test]
    fn login_logout_and_update_take_an_optional_project() {
        assert_eq!(parse(&["speedwave", "login"]), CliAction::Login(None));
        assert_eq!(
            parse(&["speedwave", "login", "--project", "My Project"]),
            CliAction::Login(some("My Project"))
        );
        assert_eq!(parse(&["speedwave", "logout"]), CliAction::Logout(None));
        assert_eq!(
            parse(&["speedwave", "logout", "--project=bar"]),
            CliAction::Logout(some("bar"))
        );
        assert_eq!(parse(&["speedwave", "update"]), CliAction::Update(None));
        assert_eq!(
            parse(&["speedwave", "update", "--project", "acme"]),
            CliAction::Update(some("acme"))
        );
    }

    #[test]
    fn extra_arguments_are_usage_errors() {
        for parts in [
            &["speedwave", "check", "junk"][..],
            &["speedwave", "self-update", "junk"],
            &["speedwave", "init", "name", "junk"],
            &["speedwave", "login", "extra", "junk"],
            &["speedwave", "login", "--project", "acme", "junk"],
            &["speedwave", "plugin", "install", "x.zip", "junk"],
            &["speedwave", "plugin", "list", "junk"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn plugin_install_list_and_remove_parse() {
        assert_eq!(
            parse(&["speedwave", "plugin", "install", "/tmp/foo.zip"]),
            CliAction::PluginInstall("/tmp/foo.zip".to_string())
        );
        assert_eq!(
            parse(&["speedwave", "plugin", "list"]),
            CliAction::PluginList
        );
        assert_eq!(
            parse(&["speedwave", "plugin", "remove", "my-plugin"]),
            CliAction::PluginRemove("my-plugin".to_string())
        );
    }

    #[test]
    fn plugin_enable_and_disable_parse_with_both_project_forms() {
        let enable = CliAction::PluginEnable {
            service_id: "slack".to_string(),
            project: "acme".to_string(),
        };
        let disable = CliAction::PluginDisable {
            service_id: "slack".to_string(),
            project: "acme".to_string(),
        };
        assert_eq!(
            parse(&[
                "speedwave",
                "plugin",
                "enable",
                "slack",
                "--project",
                "acme"
            ]),
            enable
        );
        assert_eq!(
            parse(&["speedwave", "plugin", "enable", "slack", "--project=acme"]),
            enable
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "plugin",
                "disable",
                "slack",
                "--project",
                "acme"
            ]),
            disable
        );
        assert_eq!(
            parse(&["speedwave", "plugin", "disable", "slack", "--project=acme"]),
            disable
        );
    }

    #[test]
    fn plugin_commands_with_missing_arguments_are_usage_errors() {
        for parts in [
            &["speedwave", "plugin"][..],
            &["speedwave", "plugin", "install"],
            &["speedwave", "plugin", "remove"],
            &["speedwave", "plugin", "enable"],
            &["speedwave", "plugin", "disable"],
            &["speedwave", "plugin", "enable", "slack"],
            &["speedwave", "plugin", "disable", "slack"],
            &["speedwave", "plugin", "enable", "slack", "--project"],
            &["speedwave", "plugin", "enable", "slack", "acme"],
            &[
                "speedwave",
                "plugin",
                "enable",
                "slack",
                "--project",
                "acme",
                "extra",
            ],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn an_unknown_command_or_flag_is_a_usage_error_that_names_it() {
        let command = parse_error(&["speedwave", "updatte"]);
        assert_eq!(command.exit_code(), 2);
        assert!(command.to_string().contains("updatte"), "{command}");
        let flag = parse_error(&["speedwave", "-x"]);
        assert_eq!(flag.exit_code(), 2);
        assert!(flag.to_string().contains("-x"), "{flag}");
    }

    #[test]
    fn status_stop_and_logs_do_not_exist() {
        for name in ["status", "stop", "logs"] {
            assert_eq!(parse_error(&["speedwave", name]).exit_code(), 2, "{name}");
        }
    }

    #[test]
    fn help_in_every_spelling_exits_with_zero_and_lists_the_commands() {
        for parts in [
            &["speedwave", "--help"][..],
            &["speedwave", "-h"],
            &["speedwave", "help"],
        ] {
            let error = parse_error(parts);
            assert_eq!(error.exit_code(), 0, "{parts:?}");
            assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
            let text = error.to_string();
            for command in [
                "check",
                "init",
                "login",
                "logout",
                "update",
                "self-update",
                "plugin",
            ] {
                assert!(text.contains(command), "{command} missing from: {text}");
            }
            assert!(
                text.contains("marked as default in Speedwave Desktop"),
                "{text}"
            );
            assert!(text.contains("https://speedwave.dev/docs"), "{text}");
            for line in [
                "Exit codes:",
                "0  success",
                "1  error",
                "startup refusal before the command runs",
                "3  field locked by the organization (MDM)",
                "4  the plan changed before apply",
            ] {
                assert!(text.contains(line), "{line} missing from: {text}");
            }
        }
    }

    #[test]
    fn version_in_both_spellings_exits_with_zero_and_prints_the_version() {
        for flag in ["--version", "-V"] {
            let error = parse_error(&["speedwave", flag]);
            assert_eq!(error.exit_code(), 0, "{flag}");
            assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
            assert_eq!(
                error.to_string().trim_end(),
                format!("speedwave {}", env!("SPEEDWAVE_VERSION"))
            );
        }
    }

    fn project_scope(name: &str) -> Scope {
        Scope::Project(name.to_string())
    }

    #[test]
    fn settings_get_takes_a_scope_an_optional_path_and_json() {
        assert_eq!(
            parse(&["speedwave", "settings", "get", "--project", "acme"]),
            CliAction::SettingsGet {
                scope: project_scope("acme"),
                path: None,
                json: false
            }
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "settings",
                "get",
                "--machine",
                "default_project",
                "--json"
            ]),
            CliAction::SettingsGet {
                scope: Scope::Machine,
                path: Some("default_project".to_string()),
                json: true
            }
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "settings",
                "get",
                "integrations.slack",
                "--project=acme"
            ]),
            CliAction::SettingsGet {
                scope: project_scope("acme"),
                path: Some("integrations.slack".to_string()),
                json: false
            }
        );
    }

    #[test]
    fn settings_set_takes_a_path_and_a_value() {
        assert_eq!(
            parse(&[
                "speedwave",
                "settings",
                "set",
                "--project",
                "acme",
                "integrations.slack.enabled",
                "true"
            ]),
            CliAction::SettingsSet {
                scope: project_scope("acme"),
                path: "integrations.slack.enabled".to_string(),
                value: SettingInput::Argument("true".to_string())
            }
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "settings",
                "set",
                "--machine",
                "default_project",
                "acme"
            ]),
            CliAction::SettingsSet {
                scope: Scope::Machine,
                path: "default_project".to_string(),
                value: SettingInput::Argument("acme".to_string())
            }
        );
    }

    #[test]
    fn settings_set_reads_the_value_from_stdin_when_asked() {
        assert_eq!(
            parse(&[
                "speedwave",
                "settings",
                "set",
                "--machine",
                "telemetry.headers",
                "--stdin"
            ]),
            CliAction::SettingsSet {
                scope: Scope::Machine,
                path: "telemetry.headers".to_string(),
                value: SettingInput::Stdin
            }
        );
    }

    #[test]
    fn settings_set_takes_the_value_from_exactly_one_source() {
        for parts in [
            &[
                "speedwave",
                "settings",
                "set",
                "--machine",
                "a",
                "1",
                "--stdin",
            ][..],
            &["speedwave", "settings", "set", "--machine", "a"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn a_usage_error_is_rendered_for_the_sanitized_sink_and_help_and_version_are_not() {
        let usage = parse_error(&[
            "speedwave",
            "secret",
            "set",
            "--project",
            "p",
            "slack",
            "token",
            "xoxb-1",
        ]);
        let text = diagnostic(&usage).unwrap();
        assert!(text.contains("xoxb-1"), "{text}");
        assert!(text.contains("Usage"), "{text}");
        assert_eq!(diagnostic(&parse_error(&["speedwave", "--help"])), None);
        assert_eq!(diagnostic(&parse_error(&["speedwave", "-V"])), None);
    }

    #[test]
    fn settings_set_accepts_a_value_that_starts_with_a_dash() {
        assert_eq!(
            parse(&["speedwave", "settings", "set", "--machine", "ui.zoom", "-1"]),
            CliAction::SettingsSet {
                scope: Scope::Machine,
                path: "ui.zoom".to_string(),
                value: SettingInput::Argument("-1".to_string())
            }
        );
    }

    #[test]
    fn settings_unset_takes_a_path() {
        assert_eq!(
            parse(&[
                "speedwave",
                "settings",
                "unset",
                "--project",
                "acme",
                "effort_pin"
            ]),
            CliAction::SettingsUnset {
                scope: project_scope("acme"),
                path: "effort_pin".to_string()
            }
        );
    }

    #[test]
    fn settings_commands_need_exactly_one_scope() {
        for parts in [
            &["speedwave", "settings", "get"][..],
            &[
                "speedwave",
                "settings",
                "get",
                "--project",
                "a",
                "--machine",
            ],
            &["speedwave", "settings", "set", "a", "1"],
            &[
                "speedwave",
                "settings",
                "set",
                "--machine",
                "--project",
                "a",
                "x",
                "1",
            ],
            &["speedwave", "settings", "unset", "a"],
            &["speedwave", "settings", "get", "--project="],
            &["speedwave", "settings", "get", "--project"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn settings_set_and_unset_need_their_arguments() {
        for parts in [
            &["speedwave", "settings", "set", "--machine", "path"][..],
            &["speedwave", "settings", "set", "--machine"],
            &["speedwave", "settings", "unset", "--machine"],
            &["speedwave", "settings"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn settings_schema_defaults_to_the_project_file() {
        assert_eq!(
            parse(&["speedwave", "settings", "schema"]),
            CliAction::SettingsSchema(SchemaKind::Project)
        );
        assert_eq!(
            parse(&["speedwave", "settings", "schema", "project"]),
            CliAction::SettingsSchema(SchemaKind::Project)
        );
        assert_eq!(
            parse(&["speedwave", "settings", "schema", "machine"]),
            CliAction::SettingsSchema(SchemaKind::Machine)
        );
        assert_eq!(
            parse(&["speedwave", "settings", "schema", "managed"]),
            CliAction::SettingsSchema(SchemaKind::Managed)
        );
    }

    #[test]
    fn settings_schema_rejects_an_unknown_kind() {
        assert_eq!(
            parse_error(&["speedwave", "settings", "schema", "user"]).exit_code(),
            2
        );
    }

    #[test]
    fn secret_set_and_delete_take_a_project_a_service_and_a_field() {
        assert_eq!(
            parse(&[
                "speedwave",
                "secret",
                "set",
                "--project",
                "acme",
                "slack",
                "token"
            ]),
            CliAction::SecretSet {
                project: "acme".to_string(),
                service: "slack".to_string(),
                field: "token".to_string()
            }
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "secret",
                "delete",
                "--project=acme",
                "slack",
                "token"
            ]),
            CliAction::SecretDelete {
                project: "acme".to_string(),
                service: "slack".to_string(),
                field: "token".to_string()
            }
        );
    }

    #[test]
    fn secret_commands_reject_a_value_argument_and_a_missing_project() {
        for parts in [
            &[
                "speedwave",
                "secret",
                "set",
                "--project",
                "acme",
                "slack",
                "token",
                "value",
            ][..],
            &["speedwave", "secret", "set", "slack", "token"],
            &["speedwave", "secret", "set", "--project", "acme", "slack"],
            &["speedwave", "secret", "delete", "slack", "token"],
            &["speedwave", "secret", "set", "--machine", "slack", "token"],
            &["speedwave", "secret"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn plugin_credential_set_takes_a_project_a_slug_and_a_field() {
        let expected = CliAction::PluginCredentialSet {
            project: "acme".to_string(),
            slug: "glpi".to_string(),
            field: "client_id".to_string(),
        };
        assert_eq!(
            parse(&[
                "speedwave",
                "plugin",
                "credential",
                "set",
                "--project",
                "acme",
                "glpi",
                "client_id"
            ]),
            expected
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "plugin",
                "credential",
                "set",
                "--project=acme",
                "glpi",
                "client_id"
            ]),
            expected
        );
    }

    #[test]
    fn plugin_credential_set_rejects_a_value_argument_and_a_missing_project() {
        for parts in [
            &[
                "speedwave",
                "plugin",
                "credential",
                "set",
                "--project",
                "acme",
                "glpi",
                "client_id",
                "value",
            ][..],
            &[
                "speedwave",
                "plugin",
                "credential",
                "set",
                "glpi",
                "client_id",
            ],
            &[
                "speedwave",
                "plugin",
                "credential",
                "set",
                "--project",
                "acme",
                "glpi",
            ],
            &["speedwave", "plugin", "credential"],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn integration_login_takes_a_project_a_service_and_the_sharepoint_ids() {
        assert_eq!(
            parse(&[
                "speedwave",
                "integration",
                "login",
                "--project",
                "acme",
                "slack"
            ]),
            CliAction::IntegrationLogin {
                project: "acme".to_string(),
                service: "slack".to_string(),
                client_id: None,
                tenant_id: None
            }
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "integration",
                "login",
                "--project=acme",
                "sharepoint",
                "--client-id",
                "c",
                "--tenant-id=t"
            ]),
            CliAction::IntegrationLogin {
                project: "acme".to_string(),
                service: "sharepoint".to_string(),
                client_id: Some("c".to_string()),
                tenant_id: Some("t".to_string())
            }
        );
    }

    #[test]
    fn integration_logout_takes_a_project_and_a_service() {
        assert_eq!(
            parse(&[
                "speedwave",
                "integration",
                "logout",
                "--project",
                "acme",
                "github"
            ]),
            CliAction::IntegrationLogout {
                project: "acme".to_string(),
                service: "github".to_string()
            }
        );
    }

    #[test]
    fn integration_commands_need_a_project_and_a_service() {
        for parts in [
            &["speedwave", "integration"][..],
            &["speedwave", "integration", "login", "slack"],
            &["speedwave", "integration", "login", "--project", "acme"],
            &["speedwave", "integration", "logout", "slack"],
            &["speedwave", "integration", "logout", "--project", "acme"],
            &["speedwave", "integration", "login", "--machine", "slack"],
            &[
                "speedwave",
                "integration",
                "logout",
                "--project",
                "acme",
                "slack",
                "--client-id",
                "c",
            ],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn apply_takes_a_project_and_the_flags() {
        assert_eq!(
            parse(&["speedwave", "apply", "--project", "acme"]),
            CliAction::Apply {
                project: "acme".to_string(),
                dry_run: false,
                yes: false,
                json: false
            }
        );
        assert_eq!(
            parse(&[
                "speedwave",
                "apply",
                "--project=acme",
                "--dry-run",
                "--yes",
                "--json"
            ]),
            CliAction::Apply {
                project: "acme".to_string(),
                dry_run: true,
                yes: true,
                json: true
            }
        );
    }

    #[test]
    fn apply_needs_a_project() {
        for parts in [
            &["speedwave", "apply"][..],
            &["speedwave", "apply", "--yes"],
            &["speedwave", "apply", "--machine"],
            &["speedwave", "apply", "--project="],
        ] {
            assert_eq!(parse_error(parts).exit_code(), 2, "{parts:?}");
        }
    }

    #[test]
    fn help_names_the_default_project_for_start_and_update_and_never_the_active_one() {
        let text = parse_error(&["speedwave", "--help"]).to_string();

        assert!(
            text.contains(
                "Start the default pair (harness and model) for the default project (or <p>)"
            ),
            "{text}"
        );
        assert!(
            text.contains("Rebuild container images for the default project (or <p>)"),
            "{text}"
        );
        assert!(!text.contains("active"), "{text}");
    }

    #[test]
    fn help_describes_the_pair_flags_and_the_default_subcommands() {
        let top = parse_error(&["speedwave", "--help"]).to_string();
        let set = parse_error(&["speedwave", "default", "set", "--help"]).to_string();
        let default = parse_error(&["speedwave", "default", "--help"]).to_string();

        assert!(top.contains("--harness <HARNESS>"), "{top}");
        assert!(top.contains("--model <MODEL>"), "{top}");
        assert!(top.contains("speedwave default list"), "{top}");
        assert!(set.contains("MODEL@CONFIGURATION"), "{set}");
        assert!(default.contains("--project <PROJECT>"), "{default}");
        assert!(
            default.contains("set") && default.contains("list"),
            "{default}"
        );
    }

    #[test]
    fn help_lists_the_new_commands() {
        let text = parse_error(&["speedwave", "--help"]).to_string();
        for command in ["settings", "secret", "integration", "apply", "default"] {
            assert!(text.contains(command), "{command} missing from: {text}");
        }
    }
}
