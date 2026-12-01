use std::collections::HashMap;

use crate::commands::Command;

const PRELUDE: &str = "\
type CommandArgs = Record<string, unknown> | number[] | ArrayBuffer | Uint8Array;

interface CommandOptions {
  headers: Headers | Record<string, string>;
}

type CommandRest = [args?: CommandArgs, options?: CommandOptions];

interface TauriInvoker {
  invoke<T = unknown>(cmd: string, args?: CommandArgs, options?: CommandOptions): Promise<T>;
}

";

pub(crate) fn render(commands: &[Command]) -> Result<String, String> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut functions = Vec::new();
    for command in commands {
        let function = camel_case(&command.name);
        if let Some(other) = seen.insert(function.clone(), &command.name) {
            return Err(format!(
                "commands `{other}` and `{}` both become the function `{function}`",
                command.name
            ));
        }
        functions.push(function);
    }

    let mut out = String::from(PRELUDE);
    out.push_str("export type CommandName =\n");
    for command in commands {
        out.push_str(&format!("  | '{}'\n", command.name));
    }
    out.push_str(";\n");
    for (command, function) in commands.iter().zip(&functions) {
        out.push('\n');
        if command.internal {
            out.push_str("/** @internal */\n");
        }
        out.push_str(&format!(
            "export function {function}<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T> {{\n  return tauri.invoke<T>('{}', ...rest);\n}}\n",
            command.name
        ));
    }
    Ok(out)
}

fn camel_case(snake: &str) -> String {
    let mut words = snake.split('_');
    let mut camel = words.next().unwrap_or_default().to_owned();
    for word in words {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            camel.extend(first.to_uppercase());
            camel.push_str(chars.as_str());
        }
    }
    camel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str, internal: bool) -> Command {
        Command {
            name: name.to_owned(),
            internal,
        }
    }

    #[test]
    fn renders_one_function_per_command_and_the_name_union() -> Result<(), String> {
        let out = render(&[command("get_health", false), command("e2e_probe", true)])?;
        assert!(out.contains("export type CommandName =\n  | 'get_health'\n  | 'e2e_probe'\n;"));
        assert!(out.contains("export function getHealth<T = unknown>("));
        assert!(out.contains("return tauri.invoke<T>('get_health', ...rest);"));
        Ok(())
    }

    #[test]
    fn marks_only_the_internal_command() -> Result<(), String> {
        let out = render(&[command("get_health", false), command("e2e_probe", true)])?;
        assert_eq!(out.matches("/** @internal */").count(), 1);
        assert!(out.contains("/** @internal */\nexport function e2eProbe<"));
        Ok(())
    }

    #[test]
    fn two_commands_with_the_same_function_name_are_an_error() {
        let result = render(&[command("get_x", false), command("get__x", false)]);
        assert!(matches!(result, Err(e) if e.contains("both become the function `getX`")));
    }
}
