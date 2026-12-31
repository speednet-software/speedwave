use crate::mode::Mode;
use serde_json::{Map, Value};
use std::fmt;

const SANDBOX_FLAG: &str = "--sandbox";

#[derive(Debug)]
pub(crate) struct Launch {
    pub(crate) mode: Mode,
    pub(crate) config: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchRefused {
    UnknownArguments,
    UnknownSandbox,
    SettingsNotObject,
}

impl fmt::Display for LaunchRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownArguments => write!(f, "launch_args holds more than `--sandbox <mode>`"),
            Self::UnknownSandbox => {
                write!(f, "the sandbox is neither read-only nor danger-full-access")
            }
            Self::SettingsNotObject => write!(f, "launch_settings is not a JSON object"),
        }
    }
}

impl std::error::Error for LaunchRefused {}

pub(crate) fn plan(args: &[String], settings: Option<&str>) -> Result<Launch, LaunchRefused> {
    Ok(Launch {
        mode: mode_of(args)?,
        config: config_of(settings)?,
    })
}

fn mode_of(args: &[String]) -> Result<Mode, LaunchRefused> {
    match args {
        [] => Ok(Mode::Normal),
        [flag, value] if flag == SANDBOX_FLAG => match value.as_str() {
            "read-only" => Ok(Mode::ReadOnly),
            "danger-full-access" => Ok(Mode::Normal),
            _ => Err(LaunchRefused::UnknownSandbox),
        },
        _ => Err(LaunchRefused::UnknownArguments),
    }
}

fn config_of(settings: Option<&str>) -> Result<Option<Map<String, Value>>, LaunchRefused> {
    let Some(text) = settings else {
        return Ok(None);
    };
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Ok(Some(map)),
        _ => Err(LaunchRefused::SettingsNotObject),
    }
}

#[cfg(test)]
mod tests;
