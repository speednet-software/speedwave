# ADR-072: Per-image build-input hash tags + BuildKit cache retention

## Status

Accepted

## Context

This ADR partially supersedes
[ADR-030](ADR-030-bundle-reconcile-after-app-update.md): the reconcile phase
machine and atomicity it defines stay intact; what changes is image tagging and
the rebuild decision.

Until this ADR, every container image was tagged with a single `bundle_id` — one
SHA-256 over `app_version` + the entire `containers/` and `mcp-servers/` trees +
`claude-resources/` + the pinned Claude Code version. Consequences:

- A change to **one file** in **one worker** retagged and rebuilt **all ~11
  images** on the user's machine during update reconciliation.
- Bumping the **app version alone** (every release) changed `bundle_id`, so a
  release with zero container changes still rebuilt everything.
- `prune_old_bundle_images()` unconditionally ran `nerdctl builder prune --all
--force` after every bundle change, discarding the BuildKit cache — so even
  the layers that could have been reused (apt installs, `--mount=type=cache`
  npm caches[^1]) were rebuilt from scratch.

Update reconciliation was therefore the slowest user-facing path in the app.

## Decision

### Two separate decisions instead of one `bundle_id`

The single id conflated two questions that have different correct answers:

1. **`needs_image_build`** — decided **per image**, by tag presence. Each image
   is tagged `name:<hash16>` where the hash covers the image's **declared build
   inputs**: `ImageDef.hash_inputs` (paths relative to the build root) plus its
   `--build-arg` values. A present tag is exactly the build that manifest needs;
   `build_missing_images` skips it. This also makes interrupted builds resume
   cheaply — completed tags survive the crash.
2. **`needs_reconcile`** (resources sync + project restore) — decided by the
   aggregate `bundle_id` = SHA-256(`app_version` + sorted per-image hashes +
   `claude_resources_hash`). `app_version` stays in this id **deliberately**:
   the compose template is embedded in the binary (`compose/mod.rs`
   `include_str!`) and all render logic (resource limits, env injectors) is
   code — only the app version honestly covers "the rendered compose or the
   delivery pipeline may have changed". A release therefore still re-renders
   compose and force-recreates containers (seconds), but builds **zero** images
   unless their inputs changed.

### Hash-input declarations are test-enforced

`ImageDef.hash_inputs` is the SSOT for what feeds each image's hash:

- `speedwave-claude`: the four files its Containerfile uses (explicit list —
  `containers/` also holds `claude-resources/` (synced + mounted, never baked)
  and `compose.template.yml`; neither may rebuild claude).
- Workers: own directory + `mcp-servers/shared` + `mcp-servers/tsconfig.base.json` + the npm workspaces root `mcp-servers/package.json` and `mcp-servers/package-lock.json`
  (a `shared/` change rebuilds every worker — it is baked into each via
  multi-stage COPY).

The mapping is kept honest by `hash_inputs_cover_copy_sources`: it parses every
`COPY`/`ADD` in every Containerfile (excluding `--from=` stage copies) and fails
if any source is not covered by the image's declared inputs — an undeclared
source would ship stale code without a rebuild.

The hash walk rejects symlinks (the copier dereferences them, so a skipped link
would change image content without changing the hash) but skips any
`node_modules/` directory: it is gitignored, installed via `npm ci` inside the
build (`--from=builder`), never copied from the build context, and its internal
`.bin/*` symlinks are not image content.

**Terminology:** this is a hash of **build inputs**, not image content. Base
images (`node:24-*` etc.) remain external and mutable, exactly as before
(playwright pins its base by digest; the rest float).

### State, migration, pruning

- `BundleState` gains `applied_image_hashes` (`#[serde(default)]`, additive).
  Old state files parse with an empty map → one full rebuild (same cost as any
  pre-ADR update), and the legacy `name:<old_bundle_id>` tags are pruned once.
  Downgrade is safe: old releases ignore unknown fields, see an id mismatch,
  and rebuild fully.
- The applied map and id are written **atomically, only after every project is
  restored** — unchanged from the pre-ADR atomicity invariant (pinned by
  `reconcile_partial_build_failure_does_not_mutate_applied_bundle_id`).
- Routine pruning is a **diff against this install's own applied history**
  (`prune_replaced_images`): for each image whose hash changed, remove
  `name:old_hash`. It never sweeps by repository name — repo names are global
  across data dirs/worktrees and rollback snapshots may reference old tags.
- An unchanged reconcile id with non-empty `pending_running_projects` (projects
  stopped by an update that turned out to be a no-op, e.g. a same-version
  reinstall) now **restores those projects** instead of clearing the list —
  previously a latent stranding bug masked by `app_version` always changing
  the id.

### BuildKit cache is no longer pruned on update

The unconditional `prune_buildkit_cache` call is removed from the prune path.
Cache is pruned only by the recovery ladder in `with_build_recovery` (shared by
bundle and plugin builds), in two unrecoverable states — disk-full and
containerd snapshotter corruption (`failed to stat parent`) — where cache reuse
is impossible anyway; `nerdctl system prune` does not clear BuildKit cache
mounts (unverified), so both branches call `builder prune` explicitly[^5]. Routine updates never
prune the cache. Bounded cache growth is accepted: nerdctl exposes no
`--keep-storage` budget for `builder prune` (only `--all`/`--force`)[^2], so a
threshold-based prune is deferred.

### Cross-process build lock

Image builds + tag prunes are serialised by `<data_dir>/build.lock`
(`build::with_build_lock`, same `fs2` pattern as the per-project compose lock).
Desktop reconcile, CLI update and project-switch lazy builds previously raced
freely (BuildKit serialises internally, but concurrent identical builds wasted
work and a prune could race a build). The lock is held around build+prune
sequences, never around `compose up` — consistent with ADR-066 (builds stay
outside compose locks). The CLI remains a **non-writer** of `bundle-state.json`
(test-pinned); Desktop reconcile and the setup wizard are the only writers.

## Alternatives considered

- **Separate `compose_template_hash` as the restore trigger** — rejected: the
  rendered compose also depends on `resources.rs` limits, env injectors and
  every other piece of render code in the binary; only `app_version` covers all
  of it without enumerating code paths.
- **Keep-set sweep GC** (remove every `speedwave-*` tag not in applied ∪
  current) — rejected for this change: repo names are shared across installs /
  worktrees and update rollback snapshots reference old tags; a safe sweep
  needs ownership labels. Orphans from abandoned bundles are reclaimed by the
  existing disk-full prune ladder.
- **`nerdctl builder prune --keep-storage <N>`** — not available in nerdctl
  (Docker-only flag)[^2]; revisit if upstream adds it.
- **Content-addressed plugin image tags** — deferred at first, implemented
  since: plugin tag = `<version|image_tag>-<digest16>` from the ADR-051
  signed-tree digest, previous tag recorded in
  `plugin-state/<slug>/applied_image_tag` and pruned when superseded. No
  plugins-repository change needed — the tag is produced and consumed
  entirely by this repo.

## Consequences

- A release with no container changes builds **0 images**; a one-worker change
  builds **1** (plus all workers when `mcp-servers/shared` changes — correct).
- apt/npm cache layers survive updates; rebuild time for a changed image drops
  to the layers its change actually invalidated.
- Every install pays one full rebuild on the release that introduces this ADR
  (legacy state has no per-image map).
- A hash that changes twice across a _failed_ reconcile can leave one orphan
  tag until the disk-full ladder reclaims it — accepted (bounded, rare).
- `nerdctl compose up` without `--force-recreate` will NOT recreate a container
  whose image was rebuilt under an unchanged tag[^4]. Per-image content-addressed
  tags remove that hazard: a changed image always gets a new tag, so plain
  config-hash convergence (nerdctl ≥ 2.2.0[^3]) recreates exactly what changed.
  Combined with the nerdctl 2.2.2 parity bump, this let the project-switch path
  drop `--force-recreate` (idempotent `compose_up`) — unchanged containers are
  left in place on switch. Bundle reconcile restore still uses `--force-recreate`
  (it crosses image-tag changes and must guarantee a fresh entrypoint).

[^1]:
    BuildKit `RUN --mount=type=cache` documentation — cache mounts persist
    outside image layers: <https://docs.docker.com/reference/dockerfile/#run---mounttypecache>

[^2]:
    nerdctl command reference, `nerdctl builder prune` — flags are limited to
    `--all`/`--force`; `--keep-storage` is not implemented:
    <https://github.com/containerd/nerdctl/blob/main/docs/command-reference.md#nerdctl-builder-prune>

[^3]:
    nerdctl PR #4550 "compose: align convergence with Docker Compose"
    (config-hash label `com.docker.compose.config-hash`, first released in
    v2.2.0): <https://github.com/containerd/nerdctl/pull/4550>

[^4]:
    docker/compose issue #9308 "`docker compose up --build` not recreating
    container" — rebuilding an image under an unchanged tag does not, by
    itself, cause `compose up` to recreate the container:
    <https://github.com/docker/compose/issues/9308>

[^5]:
    nerdctl FAQ, "How to clean cache in BuildKit?" — documents
    `nerdctl builder prune` as the command to remove cached BuildKit build
    objects: <https://github.com/containerd/nerdctl/blob/main/docs/faq.md>

## Amendment (SPEED-268, 2026-12-02): disk-full sweep by repository name

The rule "never sweeps by repository name" holds for routine pruning and stays.
The disk-full branch of `with_build_recovery` is the one exception. When a build
fails with `no space left on device`, tagged generations of the catalogue and
plugin repositories are the only reclaimable space left, and the diff against
the applied history never runs because it follows a successful build (a ratchet:
old generations accumulate without limit). The branch therefore runs `system
prune`[^6], lists the images of the VM, and removes with a non-forced `nerdctl rmi`
every tag of a catalogue repository (`build::IMAGES`) or of a `speedwave-mcp-*`
repository that is not in the keep set: the current bundle tags and the current
and applied tags of all installed MCP plugins (enabled in the current project or
not). A non-forced `rmi` refuses an image used by a running container and goes on
with the remaining arguments[^7]. The VM belongs to one data dir (a
`DEV_INSTANCE` has its own VM), so installs with different data dirs never
share it. When the keep set cannot be built (plugin tree digest
or manifest unreadable), no tag is removed.

Accepted: the bundle's applied tags are not in the keep set, so after a disk-full
recovery a rollback to the previous generation can need a pull or rebuild. Two
worktrees on the same `DEV_INSTANCE` share one VM with different bundle
manifests, so a sweep in one removes the other's current tags while its
containers are not running; the cost is a rebuild. A
repository named `proxy` is a catalogue name; an unrelated image of that name in
the VM would be removed too.

Not covered: containers that `nerdctl rm` cannot remove (`nil spec.Annotations`,
SPEED-268) are not verified to go with `system prune`; that needs a live VM.

[^6]:
    nerdctl command reference, `nerdctl system prune` — removes all stopped
    containers, unused networks and dangling images:
    <https://github.com/containerd/nerdctl/blob/main/docs/command-reference.md#nerdctl-system-prune>

[^7]:
    nerdctl source, `pkg/cmd/image/remove.go` — without `--force` an image used
    by a running container fails with a conflict error, the loop over the
    arguments continues and returns the errors at the end (checked on `main`
    and v1.7.7; the pinned v2.2.2 was not read):
    <https://github.com/containerd/nerdctl/blob/main/pkg/cmd/image/remove.go>
