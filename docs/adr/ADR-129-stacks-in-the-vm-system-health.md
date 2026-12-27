# ADR-129: Stacks in the VM and System Health

> **Status:** Proposed
> **Date:** 2026-12-27
> **Context:** since several project stacks run in the VM at once, Logs & Health showed only the active project and only running containers. A container that died vanished from the list, and an empty list counted as healthy. No module owned the state of the stacks in the VM.

## Decision

1. **One module owns the stacks in the VM.** `crates/speedwave-runtime/src/stacks/` (`Stacks`) reads every project's containers with one `nerdctl ps -a` filtered on the label `com.docker.compose.project`, adds one `nerdctl inspect` for `StartedAt`, `FinishedAt` and `ExitCode`, and groups them by the compose project and service labels. The read takes no project lock. A failed read is an error (`read_error` in the report), never an empty list.
2. **Expected services come from the SSOT.** `consts::BUILT_IN_SERVICES` filtered by the enabled integrations, plus the plugin services found in the rendered compose. An expected service without a container is `not_created`. A project the engine knows but the config does not is reported with `in_config: false`.
3. **Service state is `running`, `exited`, `stopped` or `not_created`.** A container that is not running is `stopped` when nerdctl's label `containerd.io/restart.explicitly-stopped` is `true` (set by `nerdctl stop`, which `compose stop` uses; cleared by `start`), otherwise `exited` with its exit code. This was read from the nerdctl 2.2.2 source and is not verified on a live engine. There is no OOM detection: nerdctl 2.2.2 has no `OOMKilled` field.
4. **"Running" means the project's `claude` container is running.** `reconcile.rs::list_running_projects`, `pii_ner_service/stacks.rs` and `LockedRuntime::claude_container_running` ask the module (`running_projects`, `EngineContainers::claude_runs`) and no longer call `compose_ps` for it.
5. **Operations run in `rt.transaction(project, ...)`.** Restart of a service and of a stack recompute the compose, run `SecurityCheck::run()` through the caller's `prepare` closure (Desktop's `render_and_save_compose`), stage the secrets and recreate; restarting a `not_created` service creates it. Stopping a service or a stack stops the containers and keeps them (`compose stop`, never `down`). Starting a stack is the existing start path. These work in read-only mode, which is enforced in the hub ([ADR-108](ADR-108-access-policy-in-the-hub-and-read-only-mode.md)) and not in these commands.
6. **Sessions are counted from the process environments of the `claude` container.** One scan of `/proc/*/environ` for `SPW_SESSION_INSTANCE_ID` returns the set of instance ids (the values only, never an environment). Desktop splits them into chat (ids of its tabs, `ChatSession::instance_handle`) and cli. A short-lived login or slash-discovery process also carries the marker and counts as cli while it runs.
7. **The report carries the host side too.** `get_system_health` replaces `get_health` and returns the VM, the PII NER detector (state, port, holder from `pii-ner.lock.json`, never the token), mcp-os, the IDE bridge, the read error and the projects. When the read fails, the projects are those of the last successful read.
8. **No new leaf crate.** The types are read by `speedwave-runtime` and by Desktop through `api::stacks`; the CLI, the proxy and the hub never read them, so a crate would add registration in about ten places for no second consumer. The pure parts (`stacks/report.rs`, `stacks/parse.rs`) have no IO.
9. **The exit 137 message stops naming memory first.** `resources.rs::OOM_MESSAGE` lists a stop from System Health, a host process restart and running out of memory without ranking them.

Not decided here: a `restart:` policy, health checks, `up --wait` and OOM labels stay out.
