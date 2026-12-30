# ADR-096: Host-Side PII NER Detector Serving the Proxy

> **Status:** Accepted
> **Date:** 2026-09-15
> **Amendment (2026-12-22):** the detector no longer lives and dies with the Desktop app's active project. It is a service of `speedwave-runtime` that the Desktop or the CLI starts when any running project with the PII NER switch on needs it, and that another process takes over when the holder exits; a proxy without a detector refuses requests instead of sending them with rules only. The sections "Discovery", "Precedence, failure and audit", "The switch, and who holds it" and "Consequences" below describe the current behaviour.
>
> **Amendment (2026-12-29):** [ADR-135](ADR-135-chat-tab-project-and-default-project.md) removes the project switch and the active project. Where the sections below say "switching the active project" or "a project switch onto a running stack", read the open of the first tab of a project whose stack runs; the detector is ensured there and nothing is rendered, as before.
> **Context:** ADR-095 gives Speedwave a neural PII detector in pure Rust. It has to run where a GPU is reachable (the host), while PII tokenization has to stay where the per-project AES-SIV key lives (the proxy container, ADR-073). This ADR records how the two meet without moving the key or widening the container's mounts.

## Decision

### Inference on the host, sealing in the proxy

A Speedwave process, the Desktop app or the CLI, hosts the model in-process (`crates/speedwave-runtime/src/pii_ner_service/`) and exposes `POST /v1/detect` over plain HTTP on `host_bind_address()` (ADR-067). The proxy, before forwarding `/v1/messages`, sends the string leaves of each `messages[].content` (the order of `pii::collect_scan_leaves`) in one request and receives one span list per leaf: UTF-8 byte offsets, label, confidence. It then seals those spans with the existing engine (`pii-engine::scan_json_with_external`) under the same category-scoped tokens as rule hits. The key never leaves the container; the host sees request text, which it already saw as the user typed it.

HTTP rather than a `HostBridge`: the bridge skeleton is WebSocket-only and the exchange is one request, one reply. The service reuses the audited pieces of the skeleton instead of reimplementing them, now shared through `speedwave-runtime` (`host_listener`, `firewall`, `mirror_relay`): `bind_with_retry` (EADDRNOTAVAIL re-detect), `load_or_create_persistent_token` (0600 UUID token), `constant_time_eq`, the Windows firewall `Once`, and the mirrored-relay lifecycle (ensure after bind, remove on stop, periodic re-ensure, ADR-080).

### Discovery through the lock schema the renderer already trusts

The service writes `<data_dir>/pii-ner.lock.json` in the host worker lock schema (`host_mcp_process::lock`, `LockService::PiiNer`) with its PID, port and token, and keeps it alive with a watchdog; the token persists in `<data_dir>/pii-ner-auth-token`, so a rendered config only changes when the port does. `compose::pii_ner::live_service_in` reads the lock and requires a live PID: it decides whether a process must take the detector over. `compose::pii_ner::recorded_service_in` reads the address and token from the lock whether or not the PID is alive, and the renderer adds a `ner` section to `proxy.json` whenever the project's switch (below) is on; a render for such a project while no lock exists fails, because starting a stack first ensures the detector:

```json
"ner": {"url": "http://host.docker.internal:<port>", "token": "...", "min_confidence": 0.6, "labels": [...]}
```

The URL goes through `compose::container_facing_port`, so under WSL2 mirrored mode it names the guest relay port. No new mount: `proxy.json` already sits in the `config:ro` volume, and `SPW_CONFIG_DIGEST` covers it, so a port change recreates the proxy. Desktop's `reconcile_compose_port` now also compares `proxy.json` with the live detector (`compose::ner_url_state`) and treats a missing mcp-os lock as absent instead of returning early.

### Precedence, failure and audit

- Existing tokens win over rules, rules win over detector spans: a span is sealed only when it lies entirely inside text no rule and no earlier token claimed; overlapping spans keep the earliest, then the longest. Observation-mode categories from the policy count detector hits without sealing them.
- Default labels (`compose::DEFAULT_NER_LABELS`) omit `ORG`, `IMEI`, `URL` and `IP_ADDRESS`: routine technical content in a coding assistant, and tokenized URLs would break tool calls. The proxy filters by label and by `min_confidence` on top of the detector's own 0.6 pipeline threshold.
- An unavailable detector (503 while the model loads, no answer, malformed answer, wrong list count, oversized request above 4 MiB) refuses the request: the proxy answers `503 {"error": "PII NER detector unavailable"}`, nothing reaches the model, and one `NER_UNAVAILABLE` / `passed` audit row with `source: "ner"` is written (the warning is logged at most once per minute). A send that gets no answer, or a 503 from a detector that is loading or being taken over, is repeated every second for up to 30 s from the arrival of the request; an answer that will not change (401, 500, a malformed body) is not repeated. Timeouts per attempt: 2 s connect, 15 s total, no redirects. A detector that is down for good therefore costs each request up to 30 s before it fails.
- Audit rows of sealed detector spans carry `source: "ner"`; rule rows are unchanged, so the hub's audit consumers see the same shape as before.

### What the detector is asked to look at

The detector sees the conversation, never the client's scaffolding. `messages[].content` is what a user typed, what a tool returned and what the assistant said: content, and the thing this feature exists to protect. `system` is written by the client (Claude Code, the Agent SDK) and is protocol — it must reach the provider byte for byte.

This boundary was learned the hard way. The first version treated both alike, and the detector reads "Claude" in "You are a Claude agent, built on Anthropic's Claude Agent SDK" as a `GIVEN_NAME` at 0.95 (0.74-1.00 across the preamble and in ordinary sentences). Every request therefore went upstream with a sealed preamble, and Anthropic rejected the OAuth leg with `rate_limit_error` and an empty message — which reads as an account limit and cost two days of looking in the wrong place. Measured on 2026-09-16, one session and one account: `GIVEN_NAME` in `ner.labels` gave 429 on every attempt, removing it gave 200 on every attempt, with `system` block 0 logged as sealed and unsealed respectively. The rule engine still scans `system`; its patterns match values (an e-mail, a PESEL), not words, so they leave the scaffolding intact.

The cost is accepted knowingly: identity that a user keeps in `CLAUDE.md` or in memory is injected into `system`, and the detector no longer sees it. Whether a never-seal term list (`Claude`, `Anthropic`, model names) should bring part of that back is a separate question, recorded for its own issue rather than settled here — it is needed for message text too, where sealing the assistant's own name confuses the agent.

Three filters sit in front of the round trip; all keep one slot per leaf, so the per-leaf answer still lands on the right string.

- Every `system` leaf is blanked, whole, per the boundary above.
- Leaves that are not prose are blanked: `type`, `id`, `tool_use_id`, `media_type`, `data`, `signature`, `url`, `file_id` (`pii::NON_PROSE_LEAF_KEYS`). The rule engine still scans them. Without this an attached image sends megabytes of base64 through the model — thousands of windows, or the 4 MiB cap, which would refuse the whole request.
- Spans already detected for a text are cached in the proxy for the process lifetime, keyed by the text's length and two per-process randomly seeded hashes, so the cache holds offsets and never request text. Two generations bound it (2048 entries each, a hit promotes the entry back into the young one). A continued conversation therefore pays for its new leaves only, and a client that retries the same body — Claude Code backs off and retries through upstream 429s, dozens of times — pays once.
- One detector call at a time per proxy (`NerClient::gate`): the host serializes inference anyway, and the caller that waits usually finds its leaves already cached by the call ahead of it. The cache is re-read after the gate for exactly that reason.

### The switch, and who holds it

The detector is off until someone turns it on. Settings, Security carries one checkbox per project next to the policy list (`projects[].policy.pii_ner_enabled` in the user config); an absent value is off, so an upgrade never starts sending conversation text to a host process on its own. A PII feature gate (the ADR-058 beta switch, or an MDM-forced policy) once sat above it and the switch resolved off with PII off; that gate is gone (ADR-058, amendment 2026-11-27), so the switch is the user's opt-in alone.

`managed-config.json` has no key for the detector: the setting belongs to the user, and an organization cannot reach it. The resolved switch (`pii_policy::resolve_pii_ner`, the per-project opt-in) drives two things: the `ner` section of `proxy.json`, and whether a running stack needs the detector service. One service serves the whole host, because loading the model costs memory and a GPU init, and it does not look at the active project.

Who starts it. A stack of a project with the switch on and an LLM provider (`pii_ner_service::project_wants_ner`) first ensures the detector and only then renders its compose: Desktop in `pii_ner_service::ensure_for_start` (`render_and_save_compose`, the explicit start paths in `containers_cmd.rs`, `reconcile_compose_port`), the CLI in `SessionDetector::ensure_for_start` (called by `session::bring_up` for a session and `speedwave login`, and by `speedwave update` directly). A project switch onto a running stack and a CLI session that attaches to one render nothing, since a running stack is left alone, but both still ensure the detector (`pii_ner_service::ensure_for_attach` from `containers_cmd::sync_host_services`, `SessionDetector::ensure_for_attach` from `session::attach_to_running_stack` and `speedwave check`), so the process that opened the project joins the guardians. While such a stack runs, a guardian checks every 5 s that some process serves the detector: Desktop's guardian covers every running stack of such a project, the CLI's guardian runs in every session of such a project. A guardian that finds no lock, or a lock whose PID is dead, starts the detector in its own process, under an exclusive start lock (`pii-ner.start.lock`), so exactly one process wins.

Which port. While a running stack has the detector address in its proxy config (`SPW_NER_URL`), a process taking over binds only the port of the lock; when that port is taken by another program the detector does not start, the log names the port and the proxy refuses requests as above. With no such stack the port of the lock is preferred and any free port is accepted. A project that starts or updates its own stack re-renders the address, so its own stack does not count as one that carries it; a project that attaches to its own running stack keeps the address it rendered (`demand_for_attach`).

Who stops it. A graceful exit of the holding process (`run_exit_cleanup`, the end of a CLI session) stops the server and leaves the lock file, so the next holder binds the same port; a crash leaves it too, and the PID check finds it dead. Switching the active project, turning the switch off in Settings and a failed switch stop nothing. `DetectorHost::stop` removes the lock and runs on factory reset and on the update stop of all running projects. A process started by the CLI never creates the Windows firewall rule and never asks for elevation: `DetectorHost::without_firewall_rule` logs one line and goes on. The Desktop app's rule (an Allow Inbound rule per program on every profile) lists the installed CLI `speedwave.exe` next to Desktop's own executable and `node.exe`, when that file exists (`firewall::host_listener_programs`), so under mirrored WSL2 the containers reach a CLI-held detector once Desktop has created the rule, and otherwise the proxy refuses after 30 s. A Desktop that predates this entry finds the CLI program missing from the rule and ensures it again on its next launch. The CLI ends its process with `std::process::exit`, which skips `Drop`, so it stops its guardian and then releases the detector explicitly (`SessionDetector::release_at_exit`); a guardian tick after the release could otherwise start the detector in the exiting process and rewrite the lock. A liveness decision for takeover also requires the port of the lock to accept a connection, so a lock whose PID was reused by another program is taken over. The CLI loads the model on the CPU, because the GPU probe is part of the Desktop build; on macOS it asks for any device. Turning the detector on in Settings takes effect on the next container restart, which is when the proxy config is rendered.

### Security gates

- `SecurityRule::SpeedwaveProxyNerUrl`: a rendered `ner.url` must be exactly `http://<HOST_GATEWAY_ALIAS>:<port>` (no other host, scheme, path, query or userinfo); the proxy applies the same check when it loads `proxy.json` and exits on violation.
- The header name `x-speedwave-pii-ner-auth` is mirrored between `consts::PII_NER_AUTH_HEADER` and `containers/proxy/src/ner.rs::NER_AUTH_HEADER` by a cross-read test.
- The service's `/health` returns only `{"status":"ok"}`; `/v1/detect` answers 401 without the token, 413 above 8 MiB, 503 with `Retry-After` while loading or after a failed load. Inference is serialized on one blocking thread behind a bounded queue (32), so a burst cannot oversubscribe the CPU or the GPU.

## Out of scope

The hub (`mcp-hub`, Node, wasm engine) keeps rules only for now; tool results flowing through it are not sent to the detector. Extending it means a Node client of the same endpoint and `scan_json_with_external` exposed through `crates/pii-engine-wasm`.

## Consequences

- Every `/v1/messages` gains one host round trip before forwarding, carrying the `messages[].content` leaves that are new to this proxy. The CPU budget for a long conversation (about 100 KB of text, several hundred windows) is measured with `make bench-pii-ner`; that full price is paid on a session's first turn, after which the cache leaves only the new message.
- The cache is per proxy process: restarting the project's containers re-detects the conversation from scratch.
- Request text now leaves the proxy container to a second process on the same machine. It is the user's own machine and the same text the Desktop UI displayed; the gate above pins the destination to the host gateway.
- Any process of a project with the switch on can hold the detector, the CLI included, so a CLI-only session has the same detector protection as a Desktop session. When the process that holds the detector exits, requests of other sessions wait (up to 30 s) for the next holder to load the model, then pass or are refused.
- The detector service lives in a user process and is not a daemon: ADR-008 stays in force, with an addendum.
