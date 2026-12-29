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

/// What the core asked for when it started the session.
#[derive(Debug, Default, Clone, Copy)]
pub struct Launch<'a> {
    /// Model for `--model`.
    pub model: Option<&'a str>,
    /// Level for `--effort`.
    pub effort: Option<&'a str>,
    /// Session for `--resume`.
    pub resume_session_id: Option<&'a str>,
    /// Message for `--resume-session-at`.
    pub resume_at_message: Option<&'a str>,
    /// Flags that follow the default flags.
    pub extra_flags: &'a [String],
    /// Value of `--settings`.
    pub settings: Option<&'a str>,
}

/// A value of the launch that would be read as a flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagLikeValue {
    /// Name of the launch field.
    pub field: &'static str,
}

impl fmt::Display for FlagLikeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} starts with a dash", self.field)
    }
}

impl std::error::Error for FlagLikeValue {}

/// Arguments of the `claude` process for one session, without the binary.
pub fn claude_args(launch: &Launch<'_>) -> Result<Vec<String>, FlagLikeValue> {
    let values = [
        ("model", launch.model),
        ("effort", launch.effort),
        ("resume_session_id", launch.resume_session_id),
        ("resume_at_message", launch.resume_at_message),
    ];
    let flag_like = values
        .iter()
        .find(|(_, value)| value.is_some_and(|v| v.starts_with('-')));
    if let Some((field, _)) = flag_like {
        return Err(FlagLikeValue { field });
    }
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

fn push_pair(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(value) = value {
        args.push(flag.to_string());
        args.push(value.to_string());
    }
}

#[cfg(test)]
mod tests;
