use crate::flags::DEFAULT_FLAGS;
use std::fmt;

const FIXED_ARGS: &[&str] = &[
    "-p",
    "--output-format",
    "stream-json",
    "--input-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--permission-prompt-tool",
    "stdio",
];

const RESERVED_FLAGS: &[&str] = &[
    "-p",
    "--print",
    "--output-format",
    "--input-format",
    "--permission-prompt-tool",
    "--resume",
    "-r",
    "--resume-session-at",
    "--effort",
    "--model",
    "--settings",
];

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Launch<'a> {
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub resume_session_id: Option<&'a str>,
    pub resume_at_message: Option<&'a str>,
    pub extra_flags: &'a [String],
    pub settings: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchRefused {
    FlagLikeValue { field: &'static str },
    ArgsNotStartingWithFlag,
    ReservedFlag,
    SettingsNotObject,
}

impl fmt::Display for LaunchRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FlagLikeValue { field } => write!(f, "{field} starts with a dash"),
            Self::ArgsNotStartingWithFlag => write!(f, "launch_args does not start with a flag"),
            Self::ReservedFlag => write!(f, "launch_args sets a flag the adapter sets itself"),
            Self::SettingsNotObject => write!(f, "launch_settings is not a JSON object"),
        }
    }
}

impl std::error::Error for LaunchRefused {}

pub(crate) fn claude_args(launch: &Launch<'_>) -> Result<Vec<String>, LaunchRefused> {
    check_launch(launch)?;
    let mut args: Vec<String> = FIXED_ARGS.iter().map(|a| a.to_string()).collect();
    push_pair(&mut args, "--resume", launch.resume_session_id);
    push_pair(&mut args, "--resume-session-at", launch.resume_at_message);
    args.extend(DEFAULT_FLAGS.iter().map(|f| f.to_string()));
    args.extend(launch.extra_flags.iter().cloned());
    push_pair(&mut args, "--effort", launch.effort);
    push_pair(&mut args, "--model", launch.model);
    push_pair(&mut args, "--settings", launch.settings);
    Ok(args)
}

fn check_launch(launch: &Launch<'_>) -> Result<(), LaunchRefused> {
    match launch_refusal(launch) {
        Some(refused) => Err(refused),
        None => Ok(()),
    }
}

fn launch_refusal(launch: &Launch<'_>) -> Option<LaunchRefused> {
    flag_like_field(launch)
        .map(|field| LaunchRefused::FlagLikeValue { field })
        .or_else(|| {
            launch
                .extra_flags
                .first()
                .is_some_and(|first| !first.starts_with('-'))
                .then_some(LaunchRefused::ArgsNotStartingWithFlag)
        })
        .or_else(|| {
            launch
                .extra_flags
                .iter()
                .any(|a| is_reserved_flag(a))
                .then_some(LaunchRefused::ReservedFlag)
        })
        .or_else(|| {
            let settings_ok = launch.settings.is_none_or(|s| {
                serde_json::from_str::<serde_json::Value>(s).is_ok_and(|v| v.is_object())
            });
            (!settings_ok).then_some(LaunchRefused::SettingsNotObject)
        })
}

fn flag_like_field(launch: &Launch<'_>) -> Option<&'static str> {
    let values = [
        ("model", launch.model),
        ("effort", launch.effort),
        ("resume_session_id", launch.resume_session_id),
        ("resume_at_message", launch.resume_at_message),
    ];
    values
        .iter()
        .find(|(_, value)| value.is_some_and(|v| v.starts_with('-')))
        .map(|(field, _)| *field)
}

fn is_reserved_flag(arg: &str) -> bool {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    RESERVED_FLAGS.contains(&name)
}

fn push_pair(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(value) = value {
        args.push(flag.to_string());
        args.push(value.to_string());
    }
}

#[cfg(test)]
mod tests;
