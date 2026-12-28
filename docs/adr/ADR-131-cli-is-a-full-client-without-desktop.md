# ADR-131: The CLI is a full client without Desktop

> **Status:** Proposed
> **Date:** 2026-12-28
> **Context:** The CLI could start a session and install plugins, but a person without Desktop (a server, a CI job, a script) could not read or change a setting, store an integration secret or apply a change to a running project. ADR-129 put every setting in a file with a schema and ADR-130 added the plan and the single apply entry, so the CLI can do all of this through `speedwave_runtime::api::settings` without a second implementation. This ADR records the command set and the rules for the new commands.

## Decision

1. **The CLI parses with `clap` (derive).** `crates/speedwave-cli/src/cli_args.rs` holds the derive structs and converts them into `CliAction` (`cli_action.rs`), the domain enum that `command_needs`, `prepare` and `commands::run` use. The hand-written `parse_action` and `print_help` are gone; `--help`, `-h`, `help`, `--version` and `-V` are clap's. A usage error exits 2; help and version exit 0.
2. **The command set grows by three groups.** The existing commands keep their syntax (`speedwave [--project p]`, `check`, `init`, `login`, `logout`, `update`, `self-update`, `plugin ...`). New:
   - `settings get (--project X | --machine) [path] [--json]`, `settings set (--project X | --machine) <path> <value>`, `settings unset (--project X | --machine) <path>` and `settings schema [project|machine|managed]`.
   - `secret set --project X <service> <field>` and `secret delete --project X <service> <field>`.
   - `apply --project X [--dry-run] [--yes] [--json]`.

   There is still no `logs`, `status` or `stop`; Desktop handles those.
3. **A path is a dotted key of the JSON form of the settings.** `settings set` and `unset` check the path against the schema from `project_settings_schema()` or `machine_settings_schema()` first (`settings_path.rs::ensure_known`: `$ref`, `anyOf`/`oneOf`/`allOf`, `properties`, `additionalProperties`), so a misspelt key is an error that names the path and not a field serde drops. The edit runs inside `settings::update` or `settings::update_machine`: the settings are serialised to JSON, the path is assigned or removed, and the result is deserialised back. A value is read as JSON, and as text when it is not JSON; an array is set whole. A value of the wrong type is an error that names the path and carries serde's expected type, and nothing is written.
4. **`settings get` reads the effective settings** (merged with the managed config, ADR-129). Text mode prints a scalar bare and a missing value as `(not set)`; `--json` prints `{"value": ..., "locked": [...]}` with the locked leaf paths under the requested path. In text mode the lock note goes to stderr, so stdout stays the value.
5. **A secret comes only from stdin or a hidden prompt.** `secret set` reads stdin to the end when stdin is not a terminal and strips exactly one trailing newline; on a terminal it uses `rpassword::prompt_password`, which prompts on the TTY and reads the password from it[^1]. There is no argument for the value, nothing is echoed or logged, and an empty value is an error. The store is `SecretStore::open(consts::data_dir())` with `SecretName::integration`; no list of services or fields is kept in the CLI.
6. **`apply` shows the plan and asks.** It prints `settings::plan(project)`. `--dry-run` stops there. With nothing pending, or with a stack that does not run, it prints the plan and starts nothing. Otherwise it asks `Apply these changes? [y/N]` on stderr unless `--yes` is given; without `--yes` and without a terminal it is a usage error. It calls `settings::apply(&runtime, project, Some(plan.id))`, so a settings change after the plan was shown fails with `ApplyError::PlanChanged` instead of applying something the person did not see.
7. **Every write command ends with the pending plan.** `settings set|unset` (project scope), `secret set|delete` and `plugin enable|disable` print what would be recreated (`plan_render.rs::render_plan`). A failure to compute it is one stderr line and does not change the exit code, because the write already happened. A machine-scope write prints no plan.
8. **Exit codes.** 0 success, 1 error, 2 usage error (clap, and `apply` without `--yes` and without a terminal), 3 a field locked by the managed config (`SettingsError::Locked`), 4 the plan changed before `apply` (`ApplyError::PlanChanged`, `PlanChangedByBuild`). `main` returns `ExitCode`; `exit_code.rs::exit_code` maps the error by `downcast_ref`, so the runtime's error types travel through `anyhow` unwrapped.
9. **Read-only mode does not block these commands** (ADR-108). The mode is enforced in the hub on the agent's tool calls, and a CLI command is not one.

## Consequences

- A script can configure and apply a project without Desktop, and can tell a lock (3) from a stale plan (4) from a failure (1).
- Exit code 2 is new for usage errors; they exited 1 before. A script that tested for 1 on a typo needs the change.
- The CLI crate depends on `clap` (already in the workspace) and `rpassword` 7.
- `speedwave settings get --json` output passes through the CLI's output sanitizer like every other line (`emit` in `main.rs`), so a value that looks like a token is redacted in it.
- The plan text is Polish where the runtime writes it (the reasons and the note); the headings around it are English.
- ADR-005 is replaced in part: the CLI is not limited to starting containers, checks and plugins.
- MDM auto-apply and `integration login|logout` are not part of this ADR.

[^1]: rpassword documentation, `prompt_password`: "Prompts on the TTY and then reads a password from TTY". <https://docs.rs/rpassword/7/rpassword/>
