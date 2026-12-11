# ADR-124: Page reading and data protection

> **Status:** Proposed
> **Date:** 2026-12-10
> **Context:** RM-87100 (Epic RM-86955). `readPage` gives the model the text of a tab the person added. This ADR records how the extension reads a page, what it must never read, how much text reaches the model, and where the local journal lives. Parts decided for the browser integration that land later (RM-87101, RM-87103) are listed with their source so stage 1 does not contradict them.

## Context

- An extension with the `debugger` permission drives a tab through the Chrome DevTools Protocol[^1]. The spikes of RM-86955 (S8, 2026-12-10) showed that CDP exposes passwords the browser saved: `DOM.getDocument` with `pierce: true` before any interaction, the `inputValue` of `DOMSnapshot` after interaction, and DOM domain events. Only the extension's code keeps that data away from the model.
- Large pages give a `DOMSnapshot` of 2.5 to 5 MiB (S8), above the 512 KiB frame to the extension and close to the 8 MiB frame to Desktop ([ADR-123](ADR-123-browser-protocol-contract-between-repositories.md)), so the raw snapshot cannot be the payload.
- Claude Code saves a tool result with no image content longer than 50,000 characters to a file instead of putting it into the conversation[^2].

## Decision

1. **Reading only through `DOMSnapshot` text extraction in the service worker.** The extension calls `DOMSnapshot.captureSnapshot`[^3] and extracts the text in its service worker; Desktop receives `{tab, origin, text}`, never the snapshot. Not allowed, in stage 1 and P2 alike (RM-86955 ticket 04): `Runtime.evaluate` or any `evalJs` tool, `DOM.getDocument` with `pierce: true`, the DOM domain, and the `inputValue` of form fields. Every CDP method the extension sends goes through one allowlist in one module, guarded by a lint and tests in the extension repository.
2. **Text below Claude Code's threshold.** `readPage` returns `{tabRef, origin, text, cursor}` with the text cut at `READ_PAGE_MAX_CHARS` = 48 000 characters and `cursor` null (`crates/browser-policy/src/decide.rs`). Paging past that is RM-87101.
3. **Decided, lands in RM-87101** (RM-86955 ticket 04 and S8 conclusions): a filter that replaces secret shapes in page text (`ghp_`, `glpat-`, `xox`, `AKIA`, `sk-`, JWT, PEM keys) with a marker, described to users as risk reduction, not protection; skipped `STYLE`, `SCRIPT`, `NOSCRIPT`, `TEMPLATE`, foreign extensions' shadow roots and ad frames; reading only `iframe` sessions with an allowed origin checked on `documentURL` at every read; screenshots behind a switch that is off by default, of the active tab in a non-minimised window only, with form fields painted over, and off while a PII policy is active (the hub passes images without tokenization); the Fetch domain enabled only for an agent's navigation; downloads cancelled during an agent operation. None of these exist in stage 1, because stage 1 has no screenshot, navigation or download tool.
4. **Local journal, never page content.** `crates/browser-journal` defines one JSON line per record: `ts`, `project` (or null) and an event tagged by `kind` (`bridge.listening`, `pairing.created`, `pairing.revoked`, `session.opened`, `session.closed`, `session.stopped`, `session.resumed`, `tab.added`, `tab.removed`, `tab.paused` with the error code and the blocking extension id but no origin, `tab.resumed`, `tool.call` with `outcome` `ok` or an error code). Every string field is a validated type: ids, tab refs, closed enums, error codes and origins without path, query or fragment. Page text, titles, paths and queries do not fit any field (`a_content_string_fits_no_field`). Desktop appends connection events to `<data_dir>/browser/journal/<yyyy-mm-dd>.jsonl` and project events to `<data_dir>/browser/audit/<project>/<yyyy-mm-dd>.jsonl`. A tool call runs only while the project's audit is writable (`journal.rs::Journal::ready`, with a 256 KiB `.reserve` file kept beside the day files so the records of admitted calls still land on a full disk); otherwise it is refused with `AUDIT_UNAVAILABLE` before anything is sent to the browser, and a `tool.call` record that cannot be appended replaces the result with the same refusal (RM-87103).
5. **The journal stays on the host.** `<data_dir>/browser` is kept out of every container mount (`SecurityRule::NoBrowserBridgeMount`, [ADR-122](ADR-122-browser-channel-and-pairing.md)) and out of the diagnostics archive (it is not a `DIAGNOSTIC_SOURCES` entry), until a legal decision on what the archive may carry. How long the journal is kept is open: retention and a journal view are not decided, and retention of browser audit data for regulated customers needs a decision with the legal department (RM-86955 map, stage 3). The refusal without a writable journal is point 4. This ADR is not legal advice.

## Consequences

- Text from a page is the one kind of browser data the model gets in stage 1. Whatever the page shows in plain text, the model reads, and other tools can send it on; this is an accepted residual risk (RM-86955 ticket 08, items 1 and 2).
- The protection against saved passwords lives in the extension's code. A bug there, or a different extension with the `debugger` permission, is outside what Speedwave controls (ticket 08, item 4).
- A page above 48 000 characters is cut until paging lands. The result does not mark the cut: `cursor` is null for every page, so the model cannot tell a cut page from a complete one by the result; the `readPage` tool description says that text longer than the limit is cut off.

## Alternatives rejected

- **The accessibility tree as the reading channel**: it is about twice the size of the snapshot (S8) and its values have to stay inside the service worker anyway.
- **The raw snapshot to Desktop, extraction in Rust**: it overflows the frame limits for large pages and moves field values out of the extension.
- **`evalJs` for flexible reading**: it gives the page's own context, saved credentials included, to whatever the model writes.

[^1]: `chrome.debugger` attaches to a tab and sends Chrome DevTools Protocol commands: https://developer.chrome.com/docs/extensions/reference/api/debugger

[^2]: Claude Code MCP documentation, output limits: a successful result with no image content longer than 50,000 characters is saved to a file: https://code.claude.com/docs/en/mcp

[^3]: Chrome DevTools Protocol, `DOMSnapshot` domain: https://chromedevtools.github.io/devtools-protocol/tot/DOMSnapshot/
