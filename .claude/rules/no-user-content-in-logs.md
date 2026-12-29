---
paths:
  - 'crates/**/*.rs'
  - 'desktop/src-tauri/**/*.rs'
  - 'desktop/src/**/*.ts'
  - 'mcp-servers/**/*.ts'
  - 'containers/compose.template.yml'
---

# No user content in logs

**User work content never reaches a log. Log the name, the identifier and the size.** The secret sanitizer (`log_sanitizer.rs`) knows the shapes of secrets (tokens, API keys, authorization headers). Work content has no shape: a password in a config file, a value from a `.env`, a customer's data, a page the agent wrote. Those pass the sanitizer untouched, and the diagnostics ZIP ships whatever the logs hold. This rule applies to Rust (`crates/`, `desktop/src-tauri/`), the Angular app (`desktop/src/`) and the Node containers (`mcp-servers/`) alike.

## What counts as user content

- Tool inputs and results, including a truncated preview of either.
- Chat text, the model's reply text, thinking text.
- Commands the agent runs and the content of files and pages it reads or writes.
- Names and paths of files the user attached or pasted.
- URLs with a query string or a fragment, and any other value the user typed into a parameter.
- Exception messages that can echo any of the above. `JSON.parse` errors quote a slice of the input; an HTTP client error quotes the response body; a worker error quotes the resource.

## What may be logged

- Tool name, service name, category (`[READ]`, `[WRITE]`, `[DELETE]`), call id, tab id, session id.
- Parameter names, with the length of each value, never the value: `os.createReminder(keys name:23,notes:23)`.
- Lengths, byte counts, counts of items, booleans such as "last char is a closing bracket", media type.
- File extension only from the closed list `paste_cmd.rs::LOGGED_EXTENSIONS` (mirrored by `LOGGED_EXTENSIONS` in `desktop/src/src/app/services/file-attachment.service.ts`, guarded by `logged_extensions_match_ts_mirror`); any other extension is logged as `other`, a name without one as `none`. A truncated extension is not enough: a crafted name puts its text after the last dot.
- Error code and error class name. Never the message.
- HTTP status. Resource identifiers that are not content (repository owner and name, issue key, pull request number, Redmine issue number) may be logged, but no log line is required to carry one: the diagnosis of an integration failure rests on the service, the tool, the error code and the time, and the user has the resource from the agent's full error message.
- A rejection reason and the length of the rejected value (path validators: `attackType`, `reason`, `pathLength`), not the value.

## Errors

- Node: log `describeError(error)` from `mcp-servers/shared/src/logger.ts`, which returns `code=<CODE> name=<Name>` and never the message. The agent still receives the full message in the tool result; only the log is reduced.
- A worker error that reaches the hub as text gets its code from a closed set: a `code` field in the JSON text, else the first matching lead of `mcp-servers/hub/src/http-bridge.ts::TOOL_ERROR_LEADS`, else `TOOL_ERROR`. Each lead is anchored at the start of the text and yields a fixed code (`NOT_FOUND`, `PERMISSION_DENIED`, `AUTH_FAILED`, `RATE_LIMITED`, `REF_NOT_FOUND`, `NO_SUCH_TOOL`, `INVALID_PARAM` (only the `Invalid <param>.` and `Invalid <param> (received: ...)` shapes of `buildTeachingMessage`), `HTTP_<status>`) or a token of a fixed shape (`net::ERR_*`, an error class from a fixed list); a code is never copied from free text. A new lead is written from the worker's real message text (its source, or the source of the pinned package for Playwright), with a case in the `error code logged for an isError result` table of `http-bridge.test.ts`. A sandbox call to a tool the service does not have logs `[executor] unknown tool service=<service> name length=<n> code=NO_SUCH_TOOL`, only when `<service>` is a service wrapper.
- Angular: log `err.name`, not `String(err)`, when the error came from parsing or from user-supplied data. `GlobalErrorHandler` forwards the error name and the stack frames, never the message.
- Rust: an error text that embeds a path or a user value is logged as a fixed sentence plus size or id, not `{e}`.

## Sentinel tests

A sentinel test pushes a known value through the real logging path and asserts that the value is in no argument the logger received and in no line written. The value is `SENTINEL-997-<channel>`; the test fails on the prefix `SENTINEL-997`, so a new channel needs no new assertion. Test behaviour (what was written), not how the code is built.

- Node, `mcp-servers/`: spy on every `console` method (`log`, `info`, `warn`, `error`, `debug`) and collect the arguments with `util.inspect(args, { depth: 8 })`, so error stacks and own properties are included. Existing tests: `mcp-servers/hub/src/no-user-content-in-logs.test.ts` (the tool call line, worker errors, sandbox `console.*`, the denylist error, the unknown tool line), `mcp-servers/shared/src/no-user-content-in-logs.test.ts` (JSON-RPC handler, transport, retry), and the per-worker tests in `mcp-servers/redmine/src/client.test.ts`, `mcp-servers/os/src/security.test.ts`, `mcp-servers/sharepoint/src/security.test.ts`, the github and gitlab `tools/validation.test.ts`, `mcp-servers/github/src/no-user-content-in-logs.test.ts` (the request log), and the `error code logged for an isError result` cases in `mcp-servers/hub/src/http-bridge.test.ts` (class and status tokens inside the message stay out of the code).
- Angular, `desktop/src/`: provide `makeMockLogger()` from `testing/mock-logger.ts` as `LoggerService`, drive the code, and assert `JSON.stringify` of all four `mock.calls` arrays does not contain `SENTINEL-997`. Existing tests: `services/chat-session-store.spec.ts` (tool input that fails to parse), `services/file-attachment.service.spec.ts` (pasted attachments), `error-handler.spec.ts` (uncaught errors).
- Rust: assert on what the code hands to the log. For a parser that returns the line it wants written, assert on the returned text (the adapter's `parser` tests, `crates/claude-code-adapter/src/parser/tests.rs`, over `LogEntry::message`; `ControlRequest::log_line`, `control_request/tests.rs`). For a pure collator, assert on the returned entries (`crates/claude-code-adapter/src/http_debug_collator/tests.rs`, the `*_logs_no_content` tests, and `stderr/tests.rs` for the stderr path). A test that installs a global `log` logger conflicts with the other logger-capturing tests in the same binary, so prefer the returned text.

A new log statement that could carry a value from the user gets a sentinel case in the nearest of these files, or a new file named `no-user-content-in-logs.test.ts` in the worker that owns it.

## Browser journal

The browser integration's journal (`<data_dir>/browser/journal/` and `<data_dir>/browser/audit/<project>/`, one JSON line per record) follows this rule by construction: `crates/browser-journal` gives every string field a validated type (timestamp, project name, ids, tab refs, closed enums, error codes, origins), so a record holds no page text, no page or tab title, no path, no query and no fragment. An origin is scheme, host and port only, the same reduction the Claude Code HTTP debug collator applies to a URL (below). `a_content_string_fits_no_field` puts a content string into every string slot of every record kind and expects the decode to fail. A new journal field gets a validated type and a case in that test; never a free-form string. The same applies to Desktop's log lines about the browser channel: frame type, error code, tab ref and origin, never page text or a title. Desktop logs one line per browser tool call (`browser/channel.rs::call_line`: the tool name from the catalogue or `unknown`, the tab ref, `ok` or the error code, the duration in ms), built from typed values only; `every_tool_call_logs_one_line_with_the_tool_tab_result_and_time_and_no_content` pushes `SENTINEL-997` through an address, a tab title, page text, typed text and the tool name. `tab.added` carries a title in the protocol (`event` frame) for the panel and the session; the journal record `tab.added` does not.

## DEBUG= is not allowed in the compose template

`DEBUG=` makes Node libraries print their internals. `DEBUG=pw:mcp:*` made the Playwright worker log every tool argument and result in multi-line blocks. No service of the rendered compose may carry a `DEBUG` environment entry, in the list form (`DEBUG=...`), the map form (`DEBUG: ...`) or bare (`DEBUG`). The guard is `compose/mod.rs`, `test_rendered_compose_has_no_debug_env_outside_the_exceptions`, which renders the template with every worker enabled and reads the result; `DEBUG_ENV_EXCEPTIONS` is the explicit exceptions list and is empty. An exception needs a named service and a reason that the service's debug output holds no user content.

## Claude Code HTTP debug output

`ANTHROPIC_LOG=debug` blocks pass through `crates/claude-code-adapter/src/http_debug_collator.rs` inside the adapter before the session log. The collator keeps method, URL without query and fragment, status, model, token limit, counts and timing. A braced block it does not recognise is reduced to its byte size; a line without braces that matches no known shape passes through. The adapter runs it on the non-JSON lines of Claude Code's stdout and on the stderr lines that open a block (`opens_debug_block`), and forwards only the summaries. The repo does not say which channel Claude Code prints the blocks on: the earlier Desktop code read them from stdout and the collator tests hold captured shapes, so both channels are covered. A stderr line that does not open a block (Claude Code's own `--debug-file /dev/stderr` trace in e2e builds, warnings) is forwarded as written, a line over 16 KiB as a note with its size, and the core writes it, cut at 16 KiB, through `log_sanitizer::sanitize`. Extend the collator when a new block shape appears; never log the raw block.

## Export window

The diagnostics export keeps only the lines inside a chosen time window (2 h, 24 h, 7 d, 30 d). The window rules are the pure leaf module `crates/speedwave-runtime/src/export_window.rs` (no IO, no file access); `desktop/src-tauri/src/diagnostics.rs` is the adapter that reads files and calls it. The timestamp shapes a source carries are declared in the `DIAGNOSTIC_SOURCES` row of that source, and the module knows only those shapes. Local logs stay complete because they serve diagnosis; this rule and the window together decide what leaves the machine.
