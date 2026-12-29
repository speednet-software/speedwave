# ADR-141: One IDE bridge per project

> **Status:** Proposed
> **Date:** 2026-12-29
> **Context:** Desktop ran one IDE bridge for the whole app, with one lock directory (`<data_dir>/ide-bridge/`) mounted into every project's `claude` container and one selected IDE in `settings.json`. Several project stacks run at once (ADR-111, ADR-130) and a chat tab belongs to one project (ADR-134), so every `claude` container saw the same bridge and the same IDE window, and a project could not have its own IDE. This ADR amends ADR-007 and ADR-014, which describe a single bridge and a single lock directory; their text is unchanged.

## Decision

1. **One bridge per project.** `ide_bridges.rs` keeps one `IdeBridge` for each project. Its host bridge name is `ide-<12 hex characters of sha256(project)>` (`bridge_name` in `bridges/ide_bridge.rs`), which is a valid bridge name for every valid project name, including names with `_` and `.`.
2. **One lock directory per project.** The lock file of a project's bridge is written to `<data_dir>/ide-bridge/<project>/` (`compose::ide_lock_dir`). The compose file mounts that directory, and only that one, read-only into the project's `claude` container at `/home/speedwave/.claude/ide`. A container never sees the lock file or the token of another project's bridge.
3. **The compose security check is exact.** `SecurityCheck::check_claude_workspace_mount` accepts the mount at `/home/speedwave/.claude/ide` only when its source is `ide_lock_dir(data_dir, project)` and its mode is `ro`. The shared `ide-bridge` directory is a violation that names the project.
4. **Lifetime.** A bridge starts with its project's stack, in the one place every stack start, restart, restore, reconcile and Apply passes (`apply_prepared`, next to the plugin bridges), and when a chat session starts for the project. It stops when the project is removed (`stop_project_ide_bridge`), on factory reset and when the app exits (`stop_all_ide_bridges`). A project name is checked before it reaches the lock directory path.
5. **The selected IDE is stored per project.** `selected_ide` is a field of the project's settings, no longer of the machine settings. The migration `ide_selection_per_project` in `speedwave-migrations` moves an existing machine-level selection to the default project when it is a registered project, drops the machine-level key, and removes the lock files left in the shared `ide-bridge` directory.
6. **One IDE window belongs to one project.** `select_ide` refuses a window that another project has selected with `IDE on port <port> is used by project '<name>'`. With `take_over` it moves the window: the new selection is written first, then the previous holder's selection is cleared. The IDE list of a project marks the windows whose workspace folders cover the project directory as suggested.
7. **System Health lists one IDE bridge row per project**, with its port, its state (`listening`, `connected`, `failed`) and its start error.

## Security

More host listeners are accepted: one per running project instead of one. Each listens where the single bridge listened (the host bind address of ADR-014 and ADR-080), has its own random port, its own authentication token and its own lock file, and accepts a connection only with that token and no browser `Origin` header. Compromising the token of one project gives access to that project's IDE connection only. The exposure grows with the number of projects, and the host firewall rule that the single bridge needed applies to each port.

## Consequences

- Two projects can have different IDE windows open at once, and a window cannot be shared by accident.
- A stack start costs one more host listener, started before the stack, and a start failure is shown in System Health for that project without blocking the stack.
- An existing `selected_ide` moves to the default project; other projects start without a selection.
- Tools outside Speedwave that read `~/.speedwave/ide-bridge/*.lock` find one subdirectory per project, not lock files in the directory itself.

## Rejected alternatives

- **Keep one bridge and route by container.** Rejected: the bridge cannot tell which container connected, and one token would stay valid for every project.
- **One lock directory with one lock file per project.** Rejected: Speedwave mounts one lock directory into each container, so a shared directory would put the tokens of all projects into every container.
