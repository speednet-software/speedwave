# ADR-006: Chat UI via claude -p --stream-json

> **Status:** Accepted
> **Context:** The Desktop needs to embed Claude Code in a chat GUI with real-time token streaming and multi-turn conversation, without a terminal.

## Decision

Run Claude Code headless (`claude -p`) with `--output-format=stream-json --input-format=stream-json --include-partial-messages`[^1][^2]. Claude emits typed NDJSON on stdout; the host writes user messages (and control responses) to stdin. The process stays alive across turns, so one subprocess serves a whole conversation.

## Why

- Headless mode (`-p`) plus `stream-json` output yields newline-delimited JSON the host can parse incrementally for real-time token streaming[^1][^2].
- `--input-format=stream-json` makes the channel bidirectional: the same long-lived subprocess handles many turns, preserving session, context, and MCP-hub state[^2].
- The chat UI gives non-technical users a far better experience than an embedded terminal, while still exposing Claude Code's real tools (Read, Edit, Bash).

## How it works

- The base CLI invocation (`-p`, `--output-format stream-json`, `--input-format stream-json`, `--verbose`, `--include-partial-messages`, `--permission-prompt-tool stdio`, plus optional `--resume`/`--resume-session-at`) is assembled by `build_claude_args()` in `desktop/src-tauri/src/chat.rs`. It does **not** add `--dangerously-skip-permissions` itself — that flag (along with `--mcp-config`, `--strict-mcp-config`, `--thinking-display summarized`) arrives through the `flags` argument, whose source is `DEFAULT_FLAGS` in `crates/speedwave-runtime/src/defaults.rs`. The security rationale for skipping permissions lives in the comment on that constant: Claude runs in an isolated, read-only, token-free, capability-dropped container.
- A background thread reads the subprocess stdout (running inside the container via container exec), feeds each line to `StreamParser::parse_line()`, and emits typed `StreamChunk` events to Angular via Tauri's `app_handle.emit("chat_stream", ...)`. Direct emission was chosen over an intermediate mpsc channel + polling bridge, which added latency and a middleman.
- Every emit is sanitized first (`sanitize_chunk` in `chat.rs`) so neither the `chat_stream` channel nor its patch mirror can leak secrets.

## Stream protocol shape

> **Amendment (2026-09-15):** The stdout reader used to reset the parser's block state on every `system` line, which dropped the remaining `input_json_delta` events because Claude Code also emits `system` lines mid-turn: task progress while a subagent or background task runs, hook lifecycle events, and status updates such as compaction[^4]. Block state is now reset by the parser alone, on `message_start` and `message_stop` (the reader never resets it), and a new `ToolInputComplete` chunk carries the full tool input from the complete `assistant` line so the frontend can heal a delta-assembled input that no longer parses. The variant list below is corrected in place.

- Output is typed NDJSON. `--include-partial-messages` makes Claude emit `stream_event` messages wrapping raw Anthropic Messages API events (`message_start`, `content_block_start/delta/stop`, `message_stop`) for real-time token, thinking, and tool-input streaming[^2][^3]. Complete `assistant` lines are not re-rendered (their text already streamed); the parser reads them for the message id and usage (ADR-046) and for the complete tool inputs (`ToolInputComplete`).
- Input lines use the `user` message shape (`{"type":"user","message":{"role":"user","content":...}}`); `content` is a string or an array of content blocks for image input. The host wire format is `WireContentBlock` (`desktop/src-tauri/src/chat.rs`, mirrored in `desktop/src/src/app/models/chat.ts`; see ADR-065).
- `StreamParser` collapses the raw events into the `StreamChunk` tagged enum (`desktop/src-tauri/src/chat.rs`, mirrored 1:1 by the TS `StreamChunk` union in `desktop/src/src/app/models/chat.ts`). It has **13 variants**: `Text`, `Thinking`, `ToolStart`, `ToolInputDelta`, `ToolInputComplete` (the full tool input from the complete `assistant` line; the frontend replaces the delta-assembled input with it, so a tool block survives lost deltas), `ToolResult`, `Result`, `AskUserQuestion`, `Error`, `SystemInit` (model from the system-init message), `RateLimit`, `UserMessageCommit` (commits a UUID onto the latest user entry, ADR-046), and `QueueDrained` (one-slot queued message drained server-side, ADR-045).
- The frontend accumulates `MessageBlock[]` during a turn; the TS `MessageBlock` union (`desktop/src/src/app/models/chat.ts`) covers `text`, `thinking`, `tool_use`, `ask_user`, `error`, `permission_prompt`, and `image` (metadata only — ADR-065). Only the `Result` chunk finalizes a turn, moving the blocks into the message list and capturing session stats (session id, cost from `total_cost_usd`, usage).

## Interactive questions, stop, retry

> **Amendment (2026-12-01):** The auto-retry below used to restart the subprocess with `start_chat` for every session-death error, which dropped the conversation the card was showing (SPEED-678, SPEED-1045). A card that knows its conversation now resumes it: `ChatSessionStore.resumeConversation` in `desktop/src/src/app/services/chat-session-store.ts` runs `resume_conversation` with the remembered session id (`_lastKnownSessionId`), and `start_chat` is used only for a card with no remembered conversation. The Auto-retry bullet is corrected in place.

- **AskUserQuestion:** Claude sends a `control_request` via `--permission-prompt-tool stdio`[^1] (up to 4 questions). The host parses an `AskUserQuestion` chunk; the frontend answers each slot via the `submit_question_answer` command, and once all slots are filled the host writes one `control_response` to stdin. A 4-question cap and a serialized-wire byte ceiling (`MAX_ASK_USER_QUESTIONS` / `MAX_ASK_USER_WIRE_BYTES` in `crates/speedwave-runtime/src/stream/`) guard against adversarial fan-out; duplicate question texts are rejected at build time.
- **Stop/interrupt:** the `stop_chat` command writes a `control_request` with `subtype: interrupt` to stdin. Claude aborts the in-flight turn, emits a `result` with an error subtype, and stays ready on the same stdin — session and history are preserved. Killing the host-side container exec would not signal the in-container process, so the protocol-level interrupt is the only reliable cancel.
- **Auto-retry:** if `send_message` fails with a session-death error ("session exited", "no active session", "Broken pipe"), `ChatSessionStore.sendMessage` resumes the card's known conversation with `resumeConversation` and sends the message once the resume has finished. Only a card with no remembered session id restarts the subprocess with `start_chat` and retries. A card whose session has already ended (`sessionEnded()`) and that has a remembered session id resumes on the next send without trying `send_message` first. A failed resume returns the text to the composer and, except after an authentication failure or when the running session was kept, keeps the session-ended banner. A send with attachments resumes the session but does not resend, because the start slot carries text only. The interrupt path never triggers this: the session is still alive after a stop.

## Chat history

The Desktop exposes Tauri commands backed by `desktop/src-tauri/src/history.rs` (wired in `desktop/src-tauri/src/main.rs`) that read Claude Code's native JSONL session files at `~/.speedwave/claude-home/<project>/.claude/projects/-workspace/*.jsonl` (resolved by `sessions_dir_impl`, with auto-discovery fallback when the `-workspace` dir name differs):

- `list_conversations(project)` — lists sessions by last activity, newest-first, with a preview (junk `/`-only sessions filtered out).
- `get_conversation(project, session_id)` — reads one session into rich `MessageBlock[]`.
- `get_project_memory(project)` — reads the project's `MEMORY.md` (empty string if absent).
- `resume_conversation(project, session_id)` — stops the current session and starts a new subprocess with `--resume <id>`.

Session ids are validated as lowercase UUID hex before any file access (path-traversal prevention).

## Rejected alternatives

- **Anthropic API directly** — no access to Claude Code's tools (Read, Edit, Bash).
- **Embedded terminal (xterm.js)** — workable, but a chat UI is better UX for non-technical users.
- **mpsc channel → polling bridge** — extra latency and a middleman vs. direct `app_handle.emit()`.
- **Finalizing on the `assistant` message** — duplicates content already streamed via `stream_event`.

## References

> **Amendment (2026-12-29, [ADR-143](ADR-143-harness-plugins-and-the-harness-protocol.md)):** `stream-json` is parsed and written by the Claude Code adapter in the harness container (`crates/claude-code-adapter`), not by Desktop. `StreamParser` and the `StreamChunk` enum are replaced by the adapter's `parser` and the protocol's events (`crates/harness-protocol`); Desktop's `chat.rs` reads protocol events, and `chat_chunk.rs::sanitize_chunk` and `detokenize_chunk` work on them. `history.rs` shows the conversations of the neutral transcript (`chat_history`) and, until imported, the Claude Code files read by `claude_history.rs`, which lists them and reads titles and resume snapshots, while the conversation rebuild is `crates/claude-code-adapter/src/history.rs`, read through `speedwave_runtime::api::harness::claude_code_conversation`; `sessions_dir_impl` is `claude_code_sessions_dir`. The decisions above hold; names of moved code describe the old location.

[^1]: Claude Code headless mode: `-p`/`--print`, `--output-format stream-json`, `--verbose`, `--include-partial-messages`. https://code.claude.com/docs/en/headless

[^2]: Claude Code CLI reference: `--input-format`, `--output-format`, `--include-partial-messages`, `--permission-prompt-tool`, `--resume`, `--dangerously-skip-permissions`, `--mcp-config`, `--strict-mcp-config`. https://code.claude.com/docs/en/cli-reference

[^3]: Claude Agent SDK streaming output: `stream_event` messages wrapping raw Anthropic Messages API events (`message_start`, `content_block_start`, `content_block_delta`, `content_block_stop`, `message_delta`, `message_stop`). https://code.claude.com/docs/en/agent-sdk/streaming-output

[^4]: Claude Agent SDK TypeScript reference: `SDKStatusMessage`, `SDKTaskStartedMessage`, `SDKTaskProgressMessage` ("emitted periodically while a subagent or background task is running"), `SDKTaskNotificationMessage`, `SDKHookStartedMessage`/`SDKHookProgressMessage`/`SDKHookResponseMessage`, all `type: "system"`. https://code.claude.com/docs/en/agent-sdk/typescript
