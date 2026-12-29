# ADR-134: A chat tab belongs to one project; the app has a default project, not an active one

> **Status:** Proposed
> **Date:** 2026-12-29
> **Context:** Desktop recorded one project as `active_project` and used it for two jobs: the project the interface shows, and the owner of sessions, settings writes and host processes. Changing it closed every chat tab, including tabs of other projects with an agent at work (ADR-090, decision 7), so tabs of two projects could not be open side by side. Several project stacks already run in the VM at once (ADR-111, ADR-130), so the single active project no longer matched what runs.

## Decision

1. **A tab has the project it was opened in, and it does not change.** `chat_registry.rs::ChatSessions::prepare(tab_id, project)` and `TabEntry.project` already carry it; the frontend now passes the project when it opens a tab (`ChatStateService.openTab(project)`) and each tab store reads its own project. Events reach a tab by `tab_id`, with no filter on the project.
2. **There is no project switch operation.** The Tauri commands `switch_project` and the events `project_switch_started`, `project_switch_succeeded` and `project_switch_failed` are gone. Opening a tab in another project is the way to work in it. The first tab of a project whose stack does not run starts that stack.
3. **`default_project` replaces `active_project`.** It is an optional project name in `settings.json` (`MachineSettings.default_project`) and is set on purpose:
   - `project::set_default_project(name)` and the Tauri command `set_default_project` write it. An unknown name fails with `Project '<name>' not found`. The command stops no stack and closes no tab.
   - `project::add_project` sets it only when it is empty. Adding a project in Desktop (`containers_cmd::add_project`) registers it, starts no stack and closes no tab.
   - When the default project is removed, `project::remove_project` assigns the first remaining project of the list, or clears the field when none remains. Removing the default project is allowed, and `check_registered` rejects only an unknown name.
   - `list_projects` returns `default_project` instead of `active_project`.
   - The managed config does not set it, as it did not set `active_project` (ADR-131).
4. **What the default project is for.** Desktop opens its first tab in it, and so does a tab opened after the last one was closed. The CLI uses it when `--project` is not given and falls back to the first project of the list when it is empty. The browser integration service takes it as its project for a session. Views outside the chat have their own view project that starts as the default project and is not saved.
5. **`active_project` in an existing `settings.json` is migrated.** The module `default_project` in `speedwave-migrations` runs after `settings_files` and before `legacy_files` (`MIGRATIONS` in `lib.rs`). It writes `default_project` from `active_project` when the project is registered and no `default_project` exists, drops the old key in every case, and leaves a file without `active_project` unchanged, which is also how a second run is a no-op. A value that is not a registered project yields no `default_project`.
6. **Closing and removing.** `remove_project` closes the tabs of that project first (`ChatSessions::drain_project`, then each session is stopped as `clear_chat_sessions` stopped them) and leaves the tabs of other projects. `drain_all` stays for app exit and `reset_chat_tabs`.
7. **Writes that name a project take it from the call.** The commands that used to fall back to the active project (`get_llm_config`, `get_security_policy`, `update_security_policy`, `set_llm_provider_key`, `build_images`) take a required `project`, as does the `project` field of `LlmConfigUpdate` (`update_llm_config`). `install_plugin` takes an optional `project` and enables the plugin nowhere when it is absent. A save that names project `b` while `a` is the current tab writes `b`.
8. **The limit of 10 tabs per app is unchanged.** `MAX_CHAT_TABS` (`crates/speedwave-runtime/src/resources.rs`) counts the tabs of all projects, and `ChatSessions::prepare` refuses the eleventh with `tab limit reached`.
9. **The `claude` memory ceiling per project is unchanged.** `resources.rs::claude_memory_gib` gives each project's `claude` container `min(6 + 3 * (MAX_CHAT_TABS - 1), max(VM GiB - 2, 6))` GiB, which is at most 33 GiB, and the compose file writes it as that container's memory limit.

This replaces decision 7 of ADR-090. The rest of ADR-090 (the registry, the identifiers, the transcript claim) stands.

## Consequences

- Tabs of different projects run side by side, and opening, closing or sending in one does not interrupt another.
- The memory ceiling is computed from the VM size alone. Nothing in the code divides it by the number of running stacks, so the ceilings of several running `claude` containers can add up to more than the VM has. Verified: the formula above and that each project's compose file gets its own limit. Not measured: what the VM does when several containers rise together, and whether the container engine or the kernel kills a process first. Until that is measured, the risk is stated, not bounded: with tabs in several projects, simultaneous memory spikes in several `claude` containers can exhaust the VM memory, and the out-of-memory kill can hit a container of a project the person is not looking at.
- A project whose stack does not run costs a stack start when its first tab opens. That start takes time and can fail. The failure belongs to the tab that triggered it and does not touch tabs of other projects.
- A bare `speedwave` in the CLI and the Desktop first tab depend on a value the person can change in Desktop; before, they depended on the last project selected there. A person who relied on "the last project I switched to" now sets the default project once.
- The host services that used to follow the active project (the `mcp-os` address repair, image builds on a bundle update, the PII policy check at start, the browser service) follow the default project or every project with a running stack. The code, not this ADR, is the record of which.

## Rejected alternatives

- **Keep `active_project` and add `tab.project` beside it.** Rejected: the active project would still close every tab when changed, and the two values could disagree for the whole life of a tab.
- **Rebind a tab to another project in place.** Rejected for the reason ADR-090 gave for `rebind_chat`: the tab's state (transcript, composer, session) belongs to the project it was opened in.
- **Scale the memory ceiling by the number of running stacks.** Not done here. It needs the measurement named in the consequences, and the per-project ceiling is the interface the compose file and `resources.rs` already agree on.
