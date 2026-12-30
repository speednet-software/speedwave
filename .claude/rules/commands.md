# Commands — always via Makefile, never cargo/npm directly

```bash
make setup-dev         # first-time: prerequisites + all dependencies
                       # - Runs npm ci in desktop/src; Tauri CLI is its locked @tauri-apps/cli (npx --prefix ../src tauri), same as CI. No cargo install tauri-cli.
make setup-dev-windows # Windows only dev setup (requires admin, self-elevates):
                       # - Installs Chocolatey toolchain and pinned Vulkan SDK (machine-wide VULKAN_SDK).
                       # - Reports missing items at the end without aborting configuration early.
                       # - Enables long paths machine-wide (registry and system Git config).
                       # - Writes ~/msvc-env.sh (MSVC env + CMAKE_GENERATOR=Ninja).
                       # - Writes gitignored desktop/src-tauri/.cargo/config.toml with short target-dir.
                       # - Never modifies committed <repo>/.cargo/config.toml.
make test           # all tests (Rust + Angular + MCP + entrypoint + desktop + proxy) — optional locally; CI runs it
make check-fmt      # fmt (root + desktop + proxy) + prettier — run before every commit, no builds/tests
make check          # lint + clippy + type-check + format — thorough local pass; CI runs the same checks as separate steps
make check-all      # check + test + coverage + audit
make check-unused   # unused code and dependencies in TypeScript (Knip --production for code, a second Knip run without it for unused devDependencies, unlisted dependencies and binaries, baseline in knip.jsonc) and unused Rust dependencies (cargo-shear in the three Cargo workspaces, baseline in [package.metadata.cargo-shear]), unused Python code (vulture on non-test `*.py`, baseline in `scripts/vulture-whitelist.py`) and unused office Python dependencies (deptry, config in `mcp-servers/office/pyproject.toml`) and unused Bash functions and variables (ShellCheck SC2329 and SC2034 on tracked `*.sh`, baseline as `# shellcheck disable=` directives with a reason), a fresh generated Tauri command file and a type-checked e2e workspace (`check-tauri-commands`, `check-e2e-types`)
make check-workflows   # zizmor (GitHub Actions security linter, `--offline`) over `.github/workflows` and `.github/actions`, installed by `scripts/install-zizmor.sh` with a pinned SHA-256; rule-wide disables in `.github/zizmor.yml`, location exceptions as inline `# zizmor: ignore[rule]` directives; run in the `ci-config` lane
make generate-tauri-commands   # regenerates desktop/src/src/app/services/tauri-commands.generated.ts from the generate_handler! list in desktop/src-tauri/src/main.rs (crates/tauri-commands, then prettier); commit the result
make check-tauri-commands   # regenerates it and fails on a git diff; part of check-unused, with check-e2e-types (tsc --noEmit in desktop/e2e)
make check-unused-swift   # macOS only: SwiftLint analyzer rule unused_declaration on Sources of each native/macos package (swift build -v log, then swiftlint analyze --compiler-log-path); public and open declarations are left to review
make dev            # desktop dev mode (Tauri + Angular hot reload)
make dev DEV_INSTANCE=speed-533
                    # second dev instance: own data dir (~/.speedwave-speed-533, own Lima VM),
                    # own bundle id (pl.speedwave.desktop.speed-533) and an ng serve port
                    # derived from the name (DEV_PORT=<port> overrides it), and its own
                    # CLI command on PATH (speedwave-speed-533; production keeps
                    # speedwave), and its own MDM policy file (managed-config-speed-533.json).
                    # One per worktree, so testing a branch does not stop the instance you work in.
make dev-config     # print the resolved data dir / identifier / TAURI_CONFIG without starting anything
make build          # build everything
make fmt / status / audit / coverage-html
```

`make dev` and every target that runs npm or npx in `desktop/src` or `mcp-servers` depend on that project's `node_modules/.package-lock.json`, the file npm writes on every install. A pattern rule rebuilds it with `npm ci` when `package-lock.json` is newer, so switching to a branch with other dependencies needs no manual install; `_tests/desktop/npm-install-sync.bats` fails when a new target that runs npm there skips it.

The browser extension in `browser-extension/` is the exception to the Makefile rule: a separate npm package with zero runtime dependencies, outside every Makefile install and outside `PRETTIER_GLOBS`, checked with `npm ci --ignore-scripts && npm run check` (typecheck, tests, build) from its own directory, which is what the `browser-extension` lane of `test.yml` runs. `node build.mjs --version X.Y.Z[+N]` stamps the release version into the manifest of both variants; `build-publish.yml` uses it for the release asset.

Granular: `test-rust`, `test-cli`, `test-pii-ner-tools`, `test-pii-ner-model`, `bench-pii-ner`, `prepare-pii-ner-model`, `clean-pii-ner-model`, `test-angular`, `test-mcp`, `test-os`, `test-swift`, `test-desktop`, `test-desktop-run`, `test-proxy`, `test-transcription`, `test-entrypoint`, `test-desktop-build`, `test-desktop-build-portable`, `test-desktop-build-macos`, `test-native-cli-plist`, `test-desktop-config`, `test-ci`, `test-e2e`, `test-e2e-desktop`, `test-e2e-audio`, `test-e2e-plugin-tamper-release`, `test-e2e-all`, `test-engine-contract`, `test-e2e-update-dirty`, `test-mcp-office-py`, `test-mcp-os-bundle`, `test-release-gate`, `setup-e2e-vms` · `build-runtime`, `build-cli`, `build-cli-release`, `build-desktop`, `build-native-macos`, `build-os-cli`, `build-mcp`, `build-angular`, `build-tauri`, `bundle-native-assets`, `bundle-static-licenses`, `verify-bundled-assets` · `check-clippy`, `check-desktop-clippy`, `check-fmt`, `check-mcp`, `check-mcp-lint`, `check-angular`, `check-angular-lint`, `check-tauri-commands`, `check-e2e-types`, `generate-tauri-commands` · `coverage-rust`, `coverage-mcp`, `coverage-angular` · `audit-rust`, `audit-npm`, `audit-root`, `audit-mcp`, `audit-playwright`, `audit-desktop`, `audit-e2e`, `audit-office`, `lock-office` · `download-lima`, `download-nodejs`, `download-wsl-resources` (+ `clean-*`) · `generate-installer-nsh`, `lint`, `install-deps`, `clean`.
