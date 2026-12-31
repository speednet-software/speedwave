const MODEL: &str = "model";
const RENAME: &str = "rename";
const SINGLE_TOKEN_COMMANDS: [&str; 2] = [MODEL, "effort"];
const SETTINGS_COMMANDS: [&str; 2] = ["config", "settings"];

/// A model a typed command asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypedModel<'a> {
    /// The argument of `/model`.
    Command(&'a str),
    /// The `model` a `/config` sets.
    Setting(&'a str),
}

/// Parses a control command (`/model <id>`, `/effort <level>`, `/rename <name>`) into `(command, argument)`.
pub fn parse_control_command(text: &str) -> Option<(&str, &str)> {
    split_command(text).filter(|(command, argument)| {
        let single_token = !argument.contains(is_space);
        *command == RENAME || (single_token && SINGLE_TOKEN_COMMANDS.contains(command))
    })
}

/// The model a typed command asks for.
pub fn typed_model(text: &str) -> Option<TypedModel<'_>> {
    let (command, argument) = split_command(text)?;
    if command == MODEL {
        Some(TypedModel::Command(argument))
    } else if SETTINGS_COMMANDS.contains(&command) {
        model_setting(argument).map(TypedModel::Setting)
    } else {
        None
    }
}

fn split_command(text: &str) -> Option<(&str, &str)> {
    let (command, argument) = text
        .trim_matches(is_space)
        .strip_prefix('/')?
        .split_once(is_space)?;
    Some((command, argument.trim_start_matches(is_space)))
}

fn model_setting(argument: &str) -> Option<&str> {
    argument
        .split(is_space)
        .filter_map(|setting| setting.split_once('='))
        .find(|(key, _)| key.eq_ignore_ascii_case(MODEL))
        .map(|(_, value)| value)
}

fn is_space(character: char) -> bool {
    character == '\u{feff}' || (character.is_whitespace() && character != '\u{85}')
}
