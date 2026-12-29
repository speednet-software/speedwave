/// Parses a control command (`/model <id>`, `/effort <level>`, `/rename <name>`) into
/// `(command, argument)`.
pub fn parse_control_command(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim();
    parse_rename(trimmed).or_else(|| parse_single_token(trimmed))
}

fn parse_rename(trimmed: &str) -> Option<(&str, &str)> {
    let name = trimmed.strip_prefix("/rename ")?.trim();
    (!name.is_empty()).then_some(("rename", name))
}

fn parse_single_token(trimmed: &str) -> Option<(&str, &str)> {
    let (command, argument) = trimmed
        .strip_prefix("/model ")
        .map(|arg| ("model", arg))
        .or_else(|| trimmed.strip_prefix("/effort ").map(|arg| ("effort", arg)))?;
    let argument = argument.trim_start();
    let single_token = !argument.is_empty() && !argument.contains(char::is_whitespace);
    single_token.then_some((command, argument))
}
