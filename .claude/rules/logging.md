---
paths:
  - 'crates/**/*.rs'
  - 'desktop/src-tauri/**/*.rs'
---

# Logging Rules

All Rust code uses the `log` crate facade for diagnostic output. **Never use `eprintln!` or `println!` for logging** — the only acceptable use of `eprintln!` is for direct user-facing CLI output (e.g., "speedwave check FAILED").

**The Desktop log path never panics on a closed stdout or stderr** (the app outlives the shell or SSH session that started it). A panic raised while the panic hook runs aborts the process; `eprintln!` and `println!` panic on a failed write, and fern's built-in stdout output panics when its stderr fallback fails too. The stdout target is therefore `main.rs::line_output` and the panic hook's stderr fallback is `main.rs::write_panic_line`; both drop write errors.

## Architecture

| Binary                        | Backend                                      | Config                                              |
| ----------------------------- | -------------------------------------------- | --------------------------------------------------- |
| Desktop (`speedwave-desktop`) | `tauri-plugin-log` v2 (file + stdout)        | Fixed at `Trace`; no runtime toggle, no UI setting. |
| CLI (`speedwave`)             | `cli_logger.rs` (file always, stderr until the terminal is handed over) | Initialized at CLI `main()` start; `RUST_LOG` filters both sinks |
| Library (`speedwave-runtime`) | `log` crate facade only (no backend opinion) | Callers provide the backend                         |

- **SSOT for secret redaction:** `crates/speedwave-runtime/src/log_sanitizer.rs` — all log output passes through `sanitize()` via the `.format()` callback in the Desktop logger and `cli_logger.rs::format_line` in the CLI logger. Secrets never reach disk or stdout.
- **Child-process failure text is shaped once, in `runtime/mod.rs::user_facing_failure_text`** (every `RealRunner` failure and `run_with_timeout`): logrus chatter lines (`level=trace|debug|info|warn|warning`) are dropped when anything else remains, the untouched output goes to `log::debug!`, and the survivors pass through `sanitize()` before the `anyhow` error exists. Error classifiers (`is_propagation_error`, `name_store_conflicts`, `is_eof_error`, …) key on `level=fatal`/`level=error` or unstructured lines, never on an `info` line. Desktop's `SwitchResult::failed` re-sanitizes whatever reaches the project-switch banner.
- **SSOT for diagnostics:** `crates/speedwave-runtime/src/diagnostic_sources.rs::DIAGNOSTIC_SOURCES` — every file surfaced in the /logs UI and packed into the diagnostics ZIP. New log file = new registry entry (non-`displayable` sources are ZIP-only); never hand-wire a path into one consumer.
- **File helpers:** timestamped chmod-600 append + rotation live in `log_file.rs` (used by the Desktop claude-session log and the host-worker drain `host_mcp_process/drain.rs`, used by mcp-os via the `WorkerSpec` trait); timestamps only via `log_ts::log_timestamp()` / mcp-shared `ts()`. Exemption: the OAuth audit log (`crates/speedwave-runtime/src/oauth_refresh/audit.rs`, ADR-060, ADR-111) is a structured audit-record contract with `chrono` RFC 3339 millisecond UTC timestamps, not a log line.
- **Claude Code `ANTHROPIC_LOG=debug` output** passes through `crates/claude-code-adapter/src/http_debug_collator.rs` (block grouping + per-transaction summarizing) inside the adapter, before it reaches the session log: on non-JSON stdout lines, and on stderr lines that open a debug block (`opens_debug_block`). Only the summaries leave the adapter. Which channel Claude Code prints the blocks on is not settled in the repo, so both are covered; every other stderr line is forwarded unchanged and the core writes it as an `ADAPTER:<tab>` line through `log_sanitizer::sanitize`. Extend the collator rather than logging raw multi-line debug blocks.
- **Poll loops log on state change only** — never one line per iteration (follow the IDE Bridge pattern).
- **Desktop log files:** `~/Library/Logs/<bundle-id>/` (macOS), `%LOCALAPPDATA%/<bundle-id>/logs` (Windows) — must match `tauri-plugin-log v2 TargetKind::LogDir`. Bundle id is `pl.speedwave.desktop` in release, `pl.speedwave.desktop.$(DEV_INSTANCE)` under `make dev` (so `pl.speedwave.desktop.dev` by default, and a named instance logs to its own directory); resolved at runtime in `desktop_log_dir()`. Rotation: 50 MB per file, `KeepSome(10)` — tauri-plugin-log prunes on every rotation; no separate cleanup timer.
- **CLI:** `cli_logger.rs::CliLogger` is the one logger, with two sinks behind env_logger's filter (default `info`, `RUST_LOG` overrides): stderr, and `<data_dir>/logs/<project>/cli.log` (`consts::cli_log_path_under`, chmod 600, truncated to its newest half above 2 MB at start, registered in `DIAGNOSTIC_SOURCES` as `cli`). The file is attached by `cli_logger::attach_file`, called only from `project_command::prepare`, once the project name is valid and the project exists in the config (an unknown or invalid project creates no `logs/<project>/` directory); `command_needs` marks the commands that resolve a project (the session, `login`, `check`, `update`, `logout`, `plugin enable`, `plugin disable`, `plugin credential set`, `settings get|set|unset --project`, `secret set|delete`, `integration login|logout`, `apply`); `init`, `plugin install`, `plugin list`, `plugin remove`, `self-update`, `settings ... --machine`, `settings schema`, help and version resolve none and log to stderr only. Lines logged before the attach on the session path stay stderr-only. Around the `container_exec` of the Claude session and of `login`, `cli_logger::hand_over_terminal()` returns a guard that silences stderr (the file still receives every line) and restores it on drop; stderr is silenced only when a file is attached, so no line is lost. While the terminal is handed over, the panic hook writes only through the logger, and `ReconnectWarnings` holds a warning back and prints it after Claude exits. `RUST_LOG=debug speedwave check` enables debug output on stderr.

## Rules for writing log statements

- **Level selection:** `error!` for failures preventing operation, `warn!` for degraded/fallback conditions, `info!` for significant lifecycle events, `debug!` for diagnostic details, `trace!` for verbose internals.
- **No `identifier:` prefixes in log messages** — the format `[{level}][{target}]` carries the module, and the `log` crate's own convention keeps context in `target` or structured data, never in message prefixes. The message is a self-contained sentence: write `warn!("failed to bind relay socket on {addr}")`, not `warn!("bind_with_retry: bind failed")`. No exceptions — a module hosting multiple subsystems disambiguates by wording the message, not by prefixing it.
- **Never log user work content** (tool inputs and results, chat text, commands, file and page content, attachment names, URLs with parameters): log name, identifier and size. The rules, the allowed metadata and the sentinel tests are in `no-user-content-in-logs.md`.
- **Never log secrets.** Do not log tokens, passwords, API keys, HTTP Authorization headers, request/response bodies, or PEM keys. The `log_sanitizer` is a safety net, not a license to log secrets. When logging errors that might contain credentials, redact explicitly.
- **CodeQL `rust/cleartext-logging` fires on the identifier name, not the value.** A name matching `oauth`, `api_key`, `secret`, `session_id` or `password` is treated as sensitive even when what reaches the log is a path, a boolean, a length, or a service id, and `assert!` messages in `#[cfg(test)]` modules count as sinks. Never reword or truncate a log line to satisfy the heuristic. A credential value reaching a log is a real bug and gets fixed; everything else is dismissed on GitHub as `false positive`, and test-module asserts as `used in tests`, each with a comment naming what the value actually is. Inline `// codeql[...]` has no effect in Rust (no `AlertSuppression.ql`, github/codeql#21637).
- **Structs containing secrets must not derive `Debug`** — implement a manual `Debug` that redacts sensitive fields, or wrap secret fields in a newtype with a redacting `Debug` impl.
- **Container/external logs** returned to the frontend (e.g., `get_all_logs`) must pass through `sanitize()` before being sent to the webview.

## Adding new sanitizer rules

When adding a new secret pattern to `log_sanitizer.rs`:

1. Add the regex + replacement to the `RULES` `LazyLock` initialization
2. Add at least one positive test (secret is redacted) and one false-positive test (normal text is unchanged)
3. Run `make test-rust` — the sanitizer tests are in `crates/speedwave-runtime/src/log_sanitizer.rs`
