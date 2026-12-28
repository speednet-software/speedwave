use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Parser, Subcommand};

use crate::cli_action::CliAction;

const AFTER_HELP: &str = "\
The active project is the one selected in Speedwave Desktop; `--project <p>`
overrides it. The working directory does not select the project.

Most commands require Speedwave Desktop to be running.
Full documentation: https://speedwave.dev/docs";

pub(crate) fn parse_from<I, T>(args: I) -> Result<CliAction, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    Cli::try_parse_from(args).map(CliAction::from)
}

#[derive(Parser)]
#[command(
    name = "speedwave",
    version = env!("SPEEDWAVE_VERSION"),
    about = "Run Claude Code in a hardened container per project",
    after_help = AFTER_HELP,
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    project: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run security and OS prerequisite checks
    Check,
    /// Register the current directory as a project
    Init { name: Option<String> },
    /// Run Anthropic OAuth login
    Login(OptionalProject),
    /// Delete Claude Code credentials for the project
    Logout(OptionalProject),
    /// Rebuild container images for the project
    Update(OptionalProject),
    /// Download the latest speedwave CLI binary
    SelfUpdate,
    /// Install, list, remove, enable and disable plugins
    #[command(subcommand)]
    Plugin(PluginCommand),
}

#[derive(Args)]
struct OptionalProject {
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    project: Option<String>,
}

#[derive(Args)]
struct RequiredProject {
    #[arg(long, value_name = "PROJECT", value_parser = NonEmptyStringValueParser::new())]
    project: String,
}

#[derive(Subcommand)]
enum PluginCommand {
    /// Install a plugin from a signed ZIP
    Install { zip: String },
    /// List installed plugins
    List,
    /// Uninstall a plugin
    Remove { slug: String },
    /// Enable a plugin for a project
    Enable {
        service_id: String,
        #[command(flatten)]
        project: RequiredProject,
    },
    /// Disable a plugin for a project
    Disable {
        service_id: String,
        #[command(flatten)]
        project: RequiredProject,
    },
}

impl From<Cli> for CliAction {
    fn from(cli: Cli) -> Self {
        match cli.command {
            None => CliAction::Run(cli.project),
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
            Command::Update(arg) => CliAction::Update(arg.project),
            Command::SelfUpdate => CliAction::SelfUpdate,
            Command::Plugin(plugin) => plugin.into(),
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

    #[test]
    fn no_arguments_start_the_session() {
        assert_eq!(parse(&["speedwave"]), CliAction::Run(None));
    }

    #[test]
    fn project_flag_starts_the_session_for_that_project() {
        assert_eq!(
            parse(&["speedwave", "--project", "beta"]),
            CliAction::Run(some("beta"))
        );
        assert_eq!(
            parse(&["speedwave", "--project=acme"]),
            CliAction::Run(some("acme"))
        );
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
            assert!(text.contains("selected in Speedwave Desktop"), "{text}");
            assert!(text.contains("https://speedwave.dev/docs"), "{text}");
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
}
