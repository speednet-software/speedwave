# Changelog

## [0.23.0](https://github.com/speednet-software/speedwave/compare/v0.22.0+303...v0.23.0+337) (2026-12-11)


### Features
- Write CLI logs to a per-project file and keep them off the Claude terminal (#1574)
- Replace the Beta features switch with feature flags (#1577)
- Encrypt secrets at rest in one secret store (#1579)
- Start the update from the first Update now click (#1599)
- Schedule, list and cancel scheduled messages (#1600)
- Add a Speedwave footer to Slack messages sent by the agent (#1609)

### Bug Fixes
- Release the rig lock when a run is cancelled (#1573)
- Turn off spellcheck and autocorrect in text fields except the chat message (#1578)
- Read worker bearers from file on every call (#1582)
- Keep legacy path reasons readable in the sanitized log (#1584)
- Stop tokenizing PII until a policy is selected (#1586)
- Resume the known conversation when a chat session has ended (#1592)
- Add GitLab connection test and sub-path support (#1596)
- Handshake HostBridge connections in separate tasks with a timeout (#1610)
- Block chat link clicks that are not http(s) or fragments (#1611)
- Bump ws, cross-spawn, serde_json and curve25519-dalek past advisories (#1612)


## [0.22.0](https://github.com/speednet-software/speedwave/compare/v0.21.0+260...v0.22.0+303) (2026-11-26)


### Features
- Delete a reminder with deleteReminder (#1509)
- Filter, search and sort listReminders and report truncation (#1510)
- Create, rename and delete reminder lists (#1530)
- Read-only mode for integrations and git push (#1523)
- List, download and delete Jira issue attachments (#1536)
- Attach, download and delete Redmine attachments (#1535)
- Bump Claude Code to 2.1.322 and add Fable 5.2 (#1533)
- Verify the release signature in self-update (#1543)
- Show subagents as a block and in a pinned panel (#1550)
- Reminder alarms on create, update and read (#1511)
- Manage issue categories and filter issues by category (#1559)
- All issue fields in writes, reads and filters from one field table (#1561)
- Show workflow progress live in the Workflow block (#1554)
- Review merge requests with anchored comments and draft notes (#1565)

### Bug Fixes
- Close the audit-schedule issue on a green audit and fail the run on red (#1524)
- Merge through the merge queue and return full PR state (#1527)
- Render release notes as one list instead of one section per beta (#1532)
- Ask for sign-in again when the claude.ai session expires (#1534)
- Read the merge-async result so mergePullRequest can enqueue (#1537)
- Bump rustls, vitest and minimatch past open security advisories (#1538)
- Keep user work content out of diagnostics archives (#1540)
- Queue a message sent while the chat session starts (#1529)
- Show tool results in a resumed chat conversation (#1542)
- Show the agent's task plan in a pinned panel above the composer (#1531)
- Keep slash-command and skill messages when a conversation resumes (#1526)
- Refresh OAuth tokens in the process that owns the session (#1541)
- Show turns Claude Code starts on its own (#1528)
- Show a resumed turn as one message and charge every response (#1546)
- Bump quinn and proxy TLS crates past RustSec advisories (#1549)
- Show Workflow tool calls and take the slash list from the session init (#1547)
- Write the policy file atomically in the late-appearing policy test (#1552)
- Keep a stopped chat session's output out of the next session (#1553)
- Run the office venv on Python 3.13 and bump soupsieve to 4.1.3 (#1556)
- Let an OAuth plugin redirect to http://localhost (#1560)
- Build the image with @playwright/mcp 0.0.86 (#1567)
- Bump cookie to 0.18.3 for RUSTSEC-2026-0594 (#1569)


## [0.21.0](https://github.com/speednet-software/speedwave/compare/v0.20.0...v0.21.0+260) (2026-11-06)


### Features
- Add --version and -V flags (#1269)
- Derive the app version from git (#1279)
- Update channel switch, beta updater endpoint and self-update by channel (#1289)
- Beta and stable release workflows, drop release-please (#1288)
- 13-lane merge gate, commitlint validate, diff-based audit (#1292)
- Show the selected update channel like the theme picker (#1295)
- Parallel chat tabs behind beta, with per-tab model selection (#1261)
- Bump Claude Code to 2.1.295 with Sonnet 5.5 and Haiku 5.5 in the catalog (#1298)
- Pause, transcribe later and a rebuilt recordings screen (#1347)
- Attach any file by paste or drop, streamed to disk (#1357)
- Per-project switch for the on-device PII detector (#1201)
- Audit all npm lockfiles including devDependencies (#1363)
- Tag proxy usage lines with a hash of the Claude Code session (#1364)
- Upload workspace files to a channel, DM or thread (#1368)
- Opt-in Slack features and teaching parameter errors (#1371)
- Open a new chat tab for an attached transcript (#1370)
- Render Mermaid diagrams and full Markdown in chat and plugin views (#1372)
- Optional speaker attribution with Nemotron-3 diarization (#1365)
- Find in chat tab with regex and case toggles (#1393)
- Control Apple Mail from the chat with in-chat confirmation (#1396)
- Show download progress while an update installs (#1401)
- Pin transcription model downloads to a Hugging Face commit (#1433)
- Native OS notifications for chat-session events (#1434)
- Caller-shaped Jira tools with parent, components, links and Markdown (#1449)
- Transcribe an audio file recorded outside Speedwave (#1450)
- Tell speakers apart in mono recordings of the meeting audio (#1469)
- Add a Ctrl+Tab switcher and marks on unseen chat tabs (#1489)
- Let the user name the speakers of a diarized transcript (#1492)
- Add a "+" attach menu to the chat composer (#1505)
- Take meeting transcription out of beta (#1514)
- Warn about unsaved changes when leaving Settings (#1207)
- Keep the computer awake while a recording, transcription or chat turn runs (#1499)
- Play a transcript line or a speaker sample from the recording (#1517)
- Git push from the container through the proxy (#1513)

### Bug Fixes
- Bump Angular to 22.2.1 for GHSA-ff3f-86qr-9cv3 (#1280)
- Bump proxy-addr to 2.0.8 for GHSA-jqcg-44mw-7w3h (#1284)
- Accept beta build numbers in release asset verification (#1290)
- Offer the newer version when the update banner goes stale (#1296)
- Stop the transcription progress bar freezing after a tab switch (#1337)
- Scope composer attachments to the chat tab that staged them (#1338)
- Give a beta without user-facing changes a placeholder note (#1342)
- Make desktop and runtime tests and clippy green on Windows (#1349)
- Default appearance mode to auto on first run (#1190)
- Persist composer draft across nav-rail tab switches (#1200)
- Disable native drag-drop so composer HTML5 DnD fires, f… (#1202)
- Build ggml for a portable CPU baseline on Windows (#1354)
- Keep chat scroll pinned and label history by session title (#1358)
- Correct ADR-083/084 to the code, close SPEED-405 follow-ups (#1122)
- Build e2e WebDriver plugin against webview2-com 0.39 (#1362)
- Isolate the office worker network on nerdctl (#1343)
- Install and detect Python 3 for the model prep on Windows (#1366)
- Estimate the transcription time left from the decode pace (#1398)
- Lift the model gate when a download finishes after a remount (#1397)
- Let Calendar, Notes and Mail ask for macOS permission on signed builds (#1402)
- Stop repeating speech at offline-pass window steps (#1404)
- Build MCP images from the lockfile and run rig e2e once per beta (#1435)
- Make transcription status colours readable in the light theme (#1448)
- Keep the Claude Code attribution block for Claude billed by an API key (#1454)
- Match gh's uppercase issue state in audit issue plan (#1463)
- Show a paste hint at Anthropic sign-in and quiet routine logs (#1465)
- Pass secrets to the e2e workflow from the beta run (#1466)
- Link the native CLI Info.plist by absolute path with a fallback (#1473)
- Upload the rig failure screenshots and the Desktop log of both e2e lanes (#1475)
- Keep recording through microphone device changes on macOS (#1474)
- Keep the attribution block whenever the stored Anthropic API key is injected (#1478)
- Open the model picker with an empty search (#1481)
- Wait for the boot reconcile before a project is ready, capture rig evidence (#1484)
- Keep reconciling a late OpenRouter cost in the chat footer (#1493)
- Outlast a stalled Lima sudo in the reap and trace it in the e2e capture (#1496)
- Answer the Lima guest's own host name from /etc/hosts (#1504)
- Record the Anthropic key kind when the key is saved (#1506)
- Reject undeclared tool arguments in every built-in worker (#1508)
- Drop an auth retry result that lands after a project switch started (#1512)
- Retry compose up when the restart monitor killed the created task (#1519)
- Keep newlines in user chat messages (#1520)
- Bump pypdf to 6.21.4 for CVE-2026-119203 to CVE-2026-119209 (#1521)

### Performance
- Read offline-pass audio without an interleaved copy (#1403)
- Diarize on the CPU when the only GPU is integrated (#1451)



## [0.20.0](https://github.com/speednet-software/speedwave/compare/v0.19.0...v0.20.0) (2026-09-25)


### Features

* Claude Code 2.1.282 with Opus 5.5 and live model/effort control ([#1268](https://github.com/speednet-software/speedwave/issues/1268)) ([0dad447](https://github.com/speednet-software/speedwave/commit/0dad447df13e2749e96217f0422562649af3d54c))


### Bug Fixes

* **ci:** fetch the Artifact Signing token before the OIDC assertion expires ([#1254](https://github.com/speednet-software/speedwave/issues/1254)) ([cee27d8](https://github.com/speednet-software/speedwave/commit/cee27d855dc71081c98b417f1d9516c6092eca97))
* **ci:** hand the Windows CLI to the signing script by a rooted path ([#1257](https://github.com/speednet-software/speedwave/issues/1257)) ([33d4e68](https://github.com/speednet-software/speedwave/commit/33d4e685d364b0e8b6fd783b35a274fc34e35a61))

## [0.19.0](https://github.com/speednet-software/speedwave/compare/v0.18.1...v0.19.0) (2026-09-24)


### Features

* Claude Code control channel, signed Windows builds, and container engine self-healing ([#1250](https://github.com/speednet-software/speedwave/issues/1250)) ([3edff14](https://github.com/speednet-software/speedwave/commit/3edff140d102525e0acc3e83c4ada20bb138b7be))


### Bug Fixes

* **ci:** grant the release build the permissions its signing jobs request ([#1251](https://github.com/speednet-software/speedwave/issues/1251)) ([43c318f](https://github.com/speednet-software/speedwave/commit/43c318f99fea40977e532be17980a04d7fdc9f99))

## [0.18.1](https://github.com/speednet-software/speedwave/compare/v0.18.0...v0.18.1) (2026-08-25)


### Bug Fixes

* virtiofs ENOENT retry on restore and rollback, error-banner Retry re-entry, Windows dir-DACL inheritance ([#1036](https://github.com/speednet-software/speedwave/issues/1036)) ([cbbc6dd](https://github.com/speednet-software/speedwave/commit/cbbc6dd78377abc6b599fba425a070e647a6a47e))

## [0.18.0](https://github.com/speednet-software/speedwave/compare/v0.17.0...v0.18.0) (2026-08-24)


### Features

* **security:** PII tokenization, Claude Opus 5, and container start reliability fixes ([#1023](https://github.com/speednet-software/speedwave/issues/1023)) ([011844b](https://github.com/speednet-software/speedwave/commit/011844bcc13620ddb42b5d9702c5fa47bc805d38))

## [0.17.0](https://github.com/speednet-software/speedwave/compare/v0.16.0...v0.17.0) (2026-07-16)


### Features

* reliability, security and transcription improvements ([#942](https://github.com/speednet-software/speedwave/issues/942)) ([14b0d3b](https://github.com/speednet-software/speedwave/commit/14b0d3bda9da7ad26568ef1fd18713905146ccb1))

## [0.16.0](https://github.com/speednet-software/speedwave/compare/v0.15.0...v0.16.0) (2026-07-13)


### Features

* MDM-enforced telemetry, bundled Claude Code plugins, Jira attachments, and session reliability fixes ([#912](https://github.com/speednet-software/speedwave/issues/912)) ([2d1c88c](https://github.com/speednet-software/speedwave/commit/2d1c88c96560d784d81778fda291841149f49515))

## [0.15.0](https://github.com/speednet-software/speedwave/compare/v0.14.1...v0.15.0) (2026-07-04)


### Features

* **runtime:** bump Claude Code to 2.1.201, add Sonnet 5 to the model catalog ([#880](https://github.com/speednet-software/speedwave/issues/880)) ([9023354](https://github.com/speednet-software/speedwave/commit/90233548260d8e9a7f218c478b692c3580249c74))

## [0.14.1](https://github.com/speednet-software/speedwave/compare/v0.14.0...v0.14.1) (2026-07-03)


### Bug Fixes

* **desktop:** drop unused Lima Darwin guest-agent so macOS notarization passes ([#872](https://github.com/speednet-software/speedwave/issues/872)) ([5d259c4](https://github.com/speednet-software/speedwave/commit/5d259c404aff9a795d5b236aa5bb898cb80de50c))

## [0.14.0](https://github.com/speednet-software/speedwave/compare/v0.13.3...v0.14.0) (2026-07-02)


### Features

* native LLM proxy + usage/cost SSOT, plugin OAuth2, Slack, meeting transcription, v0.13.3 upgrade rescue ([#864](https://github.com/speednet-software/speedwave/issues/864)) ([b1809e0](https://github.com/speednet-software/speedwave/commit/b1809e0deb636513143f48ac7921105885226000))

## [0.13.3](https://github.com/speednet-software/speedwave/compare/v0.13.2...v0.13.3) (2026-06-01)


### Bug Fixes

* **runtime:** consolidate host→engine path handling behind one SSOT (fixes Windows plugin build) ([#760](https://github.com/speednet-software/speedwave/issues/760)) ([#761](https://github.com/speednet-software/speedwave/issues/761)) ([0947982](https://github.com/speednet-software/speedwave/commit/0947982eeeae51365c9e296554c758a38aabe523))

## [0.13.2](https://github.com/speednet-software/speedwave/compare/v0.13.1...v0.13.2) (2026-05-30)


### Bug Fixes

* project selector, theme logo, plugin digest, test isolation ([#758](https://github.com/speednet-software/speedwave/issues/758)) ([05ab24b](https://github.com/speednet-software/speedwave/commit/05ab24b26ca60450112589aab3e96e61a20cc2e6))

## [0.13.1](https://github.com/speednet-software/speedwave/compare/v0.13.0...v0.13.1) (2026-05-30)


### Bug Fixes

* **desktop:** Windows wsl.conf automount, theme-aware logo, and wsl.exe log spam ([#752](https://github.com/speednet-software/speedwave/issues/752)) ([2deb41a](https://github.com/speednet-software/speedwave/commit/2deb41ae28d1f275647e0321828d6698bbb501e9))

## [0.13.0](https://github.com/speednet-software/speedwave/compare/v0.12.1...v0.13.0) (2026-05-30)


### Features

* **desktop:** Opus 4.8, theme switch, plugin manifest UX, Windows & runtime fixes ([#747](https://github.com/speednet-software/speedwave/issues/747)) ([d13c59b](https://github.com/speednet-software/speedwave/commit/d13c59b914ed7d60681627757f4a39ca39ca7910))

## [0.12.1](https://github.com/speednet-software/speedwave/compare/v0.12.0...v0.12.1) (2026-05-27)


### Bug Fixes

* runtime compose lock, desktop log/path fixes, e2e bzip2 ([#733](https://github.com/speednet-software/speedwave/issues/733)) ([53e043c](https://github.com/speednet-software/speedwave/commit/53e043c8084c587e08bc48927390f73b8cc5694d))

## [0.12.0](https://github.com/speednet-software/speedwave/compare/v0.11.0...v0.12.0) (2026-05-26)


### ⚠ BREAKING CHANGES

* **linux:** Linux host support dropped ([ADR-059](https://github.com/speednet-software/speedwave/blob/main/docs/adr/ADR-059-drop-linux-support.md)). macOS (Lima) and Windows (WSL2) remain the only supported host platforms. ([#670](https://github.com/speednet-software/speedwave/issues/670))


### Features

* **plugins:** plugin bridge dev UX — stable port, persistent token, plugin detail UI, auto-enable for optional secrets ([#719](https://github.com/speednet-software/speedwave/issues/719))
* **desktop,cli:** image paste end-to-end via file-mount (SPEED-92, ADR-065) ([#713](https://github.com/speednet-software/speedwave/issues/713))
* **desktop:** delete conversation from history sidebar ([#711](https://github.com/speednet-software/speedwave/issues/711))
* **runtime:** local LLM provider end-to-end + VPN inheritance ([#707](https://github.com/speednet-software/speedwave/issues/707))
* **runtime:** playwright reaches host.docker.internal for local dev server testing ([#706](https://github.com/speednet-software/speedwave/issues/706))
* **runtime:** consolidate host-gateway alias to single SSOT + disk-full auto-prune ([#703](https://github.com/speednet-software/speedwave/issues/703))
* **mcp-context7:** native Context7 integration with optional API key ([#673](https://github.com/speednet-software/speedwave/issues/673))
* **mcp-atlassian:** Atlassian (Jira + Confluence) built-in MCP worker ([#635](https://github.com/speednet-software/speedwave/issues/635))
* **mcp-github:** GitHub built-in MCP worker + ADR-053 ([#633](https://github.com/speednet-software/speedwave/issues/633))
* **mcp-sharepoint:** pages/lists CRUD + host-side oauth refresh (ADR-060) ([#671](https://github.com/speednet-software/speedwave/issues/671))
* **office:** built-in mcp-office worker — Word/Excel/PowerPoint/PDF read·write·convert·charts ([#644](https://github.com/speednet-software/speedwave/issues/644))
* **host-exec:** per-project Host Exec worker (ADR-054, SPW-83) + log timestamp SSOT ([#657](https://github.com/speednet-software/speedwave/issues/657))
* **desktop:** meeting transcription — local Whisper + diarization, host audio capture (ADR-056) ([#658](https://github.com/speednet-software/speedwave/issues/658))
* **desktop:** beta-features toggle in tray menu (ADR-055) ([#660](https://github.com/speednet-software/speedwave/issues/660))
* **desktop:** gate office + host-exec behind beta toggle (ADR-058) ([#663](https://github.com/speednet-software/speedwave/issues/663))
* **runtime:** lazy build of enabled worker images (SPW-203) ([#659](https://github.com/speednet-software/speedwave/issues/659))
* **desktop:** clipboard bridge for Claude auth URL + speedwave login wrapper ([#620](https://github.com/speednet-software/speedwave/issues/620))


### Code Refactoring

* **runtime,desktop:** host-side bridges + host MCP worker consolidation ([#708](https://github.com/speednet-software/speedwave/issues/708))
* **desktop,mcp:** unify OAuth device flow + harden state validation ([#714](https://github.com/speednet-software/speedwave/issues/714))


### Bug Fixes

* **runtime,desktop:** release node.exe before Windows installer overwrite ([#712](https://github.com/speednet-software/speedwave/issues/712))
* **runtime:** support `\\wsl.localhost\Speedwave\` project paths with helpful cross-distro error ([#709](https://github.com/speednet-software/speedwave/issues/709))
* **security:** Windows shell ban-list + Windows build CI fixes ([#700](https://github.com/speednet-software/speedwave/issues/700))
* **desktop:** unblock Windows build — pin sherpa-onnx prebuilt to MD-Release variant ([#697](https://github.com/speednet-software/speedwave/issues/697))
* **mcp-sharepoint,desktop:** make OAuth refresh resilient under watchdog restart ([#680](https://github.com/speednet-software/speedwave/issues/680))
* **macos:** Calendar TCC silent-reject + unify 4 OS integrations ([#618](https://github.com/speednet-software/speedwave/issues/618))
* **desktop:** unregister WSL distro and clean bundled Node.js on Windows uninstall ([#613](https://github.com/speednet-software/speedwave/issues/613), [#616](https://github.com/speednet-software/speedwave/issues/616))
* **runtime:** gate per-integration claude-resources by `ENABLED_SERVICES` ([#718](https://github.com/speednet-software/speedwave/issues/718))
* **runtime:** bump Claude Code to 2.1.143 ([#683](https://github.com/speednet-software/speedwave/issues/683))
* **desktop:** hide Claude Code synthetic user entries from chat history ([#710](https://github.com/speednet-software/speedwave/issues/710))
* **mcp-sharepoint:** reject URL-form site_id with clear setup guidance ([#678](https://github.com/speednet-software/speedwave/issues/678))
* **ci:** strip MSYS2 backslash escape from sha256sum output ([#699](https://github.com/speednet-software/speedwave/issues/699))
* **desktop:** stage oauth worker in Windows bundle-build-context.ps1 ([#677](https://github.com/speednet-software/speedwave/issues/677))
* unify MCP worker init around shared SSOT + atomic reconcile, remove Stop hook ([#705](https://github.com/speednet-software/speedwave/issues/705))
* **macos:** raise minimumSystemVersion to 10.15 — required by whisper.cpp ([#668](https://github.com/speednet-software/speedwave/issues/668))
* **desktop:** refresh tray after setup completes, not after create_project ([#665](https://github.com/speednet-software/speedwave/issues/665))
* **runtime:** use OsStr byte sort in compute_plugin_digest ([#666](https://github.com/speednet-software/speedwave/issues/666))
* **desktop:** expose Opus 4.6 + log llm writes + honest default label ([#617](https://github.com/speednet-software/speedwave/issues/617))
* **desktop:** emit PowerShell-shaped Claude auth command on Windows ([#615](https://github.com/speednet-software/speedwave/issues/615))
* **runtime:** propagate host timezone into all containers ([#619](https://github.com/speednet-software/speedwave/issues/619))
* **runtime:** harden plugin manifest validation ([#630](https://github.com/speednet-software/speedwave/issues/630))


### CI/Release

* **release:** close 6 coverage gaps in release-please-config + backmerge AUTO_RESOLVE_FILES; add anti-regression test (`_tests/desktop/backmerge-alignment.bats`) ([#725](https://github.com/speednet-software/speedwave/issues/725))

## [0.11.0](https://github.com/speednet-software/speedwave/compare/v0.10.0...v0.11.0) (2026-05-19)


### Features

* **release:** v0.11.0 — Office worker, meeting transcription, Atlassian/GitHub/Context7 MCPs, host-exec, drop Linux ([#696](https://github.com/speednet-software/speedwave/issues/696)) ([ee399a9](https://github.com/speednet-software/speedwave/commit/ee399a900a21d4a86143c29d54f8259993c0a811))

## [0.10.0](https://github.com/speednet-software/speedwave/compare/v0.9.0...v0.10.0) (2026-05-05)


### Features

* release v0.10.0 — Claude 2.1.126 + 1M context, async plugin install, multi-question AskUser ([#607](https://github.com/speednet-software/speedwave/issues/607)) ([2263af5](https://github.com/speednet-software/speedwave/commit/2263af58ae1b5dcdfd89c363282c14d79a604b75))

## [0.9.0](https://github.com/speednet-software/speedwave/compare/v0.8.0...v0.9.0) (2026-04-29)


### ⚠ BREAKING CHANGES

* **desktop:** plugin.json api_key_env field is no longer honored; LiteLLM proxy container removed. Users on external (non-local) providers must migrate to Anthropic or a local provider.

### Features

* **desktop:** CDK migration, terminal redesign, LLM auto-discover, brand icons + runtime hardening ([#576](https://github.com/speednet-software/speedwave/issues/576)) ([26cfb67](https://github.com/speednet-software/speedwave/commit/26cfb67abd3b7ea7e3173ccb5ef221bd5fd83c25))

## [0.8.0](https://github.com/speednet-software/speedwave/compare/v0.7.5...v0.8.0) (2026-04-16)


### Features

* **ci:** add Phase 3 code review and stop Lima VM on app close ([#500](https://github.com/speednet-software/speedwave/issues/500)) ([426ee68](https://github.com/speednet-software/speedwave/commit/426ee682b5090b8dd33c585bb6273f5be0e8e942))

## [0.7.5](https://github.com/speednet-software/speedwave/compare/v0.7.4...v0.7.5) (2026-04-16)


### Bug Fixes

* **runtime:** auto-rebuild plugins and prune BuildKit cache ([#495](https://github.com/speednet-software/speedwave/issues/495)) ([ef1e11c](https://github.com/speednet-software/speedwave/commit/ef1e11c1f1ad99f7cc29ae4d5f7cd393c4d8c62f))

## [0.7.4](https://github.com/speednet-software/speedwave/compare/v0.7.3...v0.7.4) (2026-04-16)


### Bug Fixes

* **runtime:** auto-prune old bundle images + harden plan-loop tooling ([#481](https://github.com/speednet-software/speedwave/issues/481)) ([#483](https://github.com/speednet-software/speedwave/issues/483)) ([09905b7](https://github.com/speednet-software/speedwave/commit/09905b7f38ea2b4fcc374ddb123ec69165b7037b))

## [0.7.3](https://github.com/speednet-software/speedwave/compare/v0.7.2...v0.7.3) (2026-04-15)


### Bug Fixes

* **security:** add missing macOS entitlements and CloudStorage TCC access ([#476](https://github.com/speednet-software/speedwave/issues/476)) ([3bedaa6](https://github.com/speednet-software/speedwave/commit/3bedaa642d99e175a41183311a3cd864e13a3feb))

## [0.7.2](https://github.com/speednet-software/speedwave/compare/v0.7.1...v0.7.2) (2026-04-15)


### Bug Fixes

* **release:** import Apple cert into keychain before tauri-action on macOS ([#469](https://github.com/speednet-software/speedwave/issues/469)) ([8354e27](https://github.com/speednet-software/speedwave/commit/8354e27ba5e6b406554237a2dcfb002407c9b2fc))
* sign bundled macOS binaries and close vite/rustls-webpki CVEs ([#461](https://github.com/speednet-software/speedwave/issues/461)) ([856afcb](https://github.com/speednet-software/speedwave/commit/856afcb3755c815f14b168ee8a2e7a56927e042a))

## [0.7.1](https://github.com/speednet-software/speedwave/compare/v0.7.0...v0.7.1) (2026-04-13)


### Bug Fixes

* **runtime:** mitigate CLI TUI hang on long streams via NO_FLICKER ([#452](https://github.com/speednet-software/speedwave/issues/452)) ([#454](https://github.com/speednet-software/speedwave/issues/454)) ([f85ff4e](https://github.com/speednet-software/speedwave/commit/f85ff4e34fcc3e9f57719391266900278404f5cd))

## [0.7.0](https://github.com/speednet-software/speedwave/compare/v0.6.1...v0.7.0) (2026-04-13)

Major release with 26 user-visible changes. Highlights: statusline rewrite with live Claude Code data, per-plugin CPU limits, major chat session lifecycle fixes, and MCP spec 2025-11-25 compliance. Batched in [#430](https://github.com/speednet-software/speedwave/pull/430).

### Features

#### Runtime & Containers

* **runtime:** add per-plugin `cpu_limit`, set effort level max ([#406](https://github.com/speednet-software/speedwave/pull/406))
* **containers:** rewrite statusline with real data from Claude Code API ([#401](https://github.com/speednet-software/speedwave/pull/401))
* **containers:** show git branch in statusline ([#402](https://github.com/speednet-software/speedwave/pull/402))

#### Desktop

* **desktop:** redesign chat status bar to match container statusline ([#420](https://github.com/speednet-software/speedwave/pull/420))

#### CLI

* **cli:** add automated plan→review→implement→verify loop ([#375](https://github.com/speednet-software/speedwave/pull/375))

#### CI

* **ci:** rename macOS .dmg files to clarify Apple Silicon vs Intel ([#378](https://github.com/speednet-software/speedwave/pull/378))

### Bug Fixes

#### Desktop

* **desktop:** fix chat session lifecycle — New Chat/Resume hang, race conditions, dev/prod isolation ([#415](https://github.com/speednet-software/speedwave/pull/415))
* **desktop:** redesign integration enable/configure UX ([#399](https://github.com/speednet-software/speedwave/pull/399))
* **desktop:** format Settings timestamps as DD-MM-YYYY HH:MM:SS ([#403](https://github.com/speednet-software/speedwave/pull/403))
* **desktop:** resolve code review findings ([#379](https://github.com/speednet-software/speedwave/pull/379))

#### Runtime

* **runtime:** improve plugin container limits, VM diagnostics, and reconcile flow ([#396](https://github.com/speednet-software/speedwave/pull/396))

#### MCP

* **mcp:** MCP spec 2025-11-25 compliance, self-declaring worker policy, and platform fixes ([#405](https://github.com/speednet-software/speedwave/pull/405))

#### CLI

* **cli:** improve plan-loop convergence and reduce review churn ([#380](https://github.com/speednet-software/speedwave/pull/380))

#### Other

* silence cross-target unused warnings surfaced by e2e ([#429](https://github.com/speednet-software/speedwave/pull/429))

### Dependencies

Extensive Dependabot batch covering Rust (`rust-minor-patch` [#383](https://github.com/speednet-software/speedwave/pull/383), `rust-desktop-minor-patch` [#388](https://github.com/speednet-software/speedwave/pull/388)), npm desktop (group [#397](https://github.com/speednet-software/speedwave/pull/397), `eslint` 9→10 [#390](https://github.com/speednet-software/speedwave/pull/390), `hono` [#410](https://github.com/speednet-software/speedwave/pull/410), `@hono/node-server` [#409](https://github.com/speednet-software/speedwave/pull/409)), npm mcp-servers (group [#417](https://github.com/speednet-software/speedwave/pull/417), `vite` 7→8 [#416](https://github.com/speednet-software/speedwave/pull/416), `eslint` 9→10 [#387](https://github.com/speednet-software/speedwave/pull/387), `@types/node` 24→25 [#386](https://github.com/speednet-software/speedwave/pull/386)), npm e2e (`fast-xml-parser` [#412](https://github.com/speednet-software/speedwave/pull/412), `basic-ftp` [#411](https://github.com/speednet-software/speedwave/pull/411), `lodash` [#377](https://github.com/speednet-software/speedwave/pull/377)).

### Known Issues / Follow-ups

Code review of [#430](https://github.com/speednet-software/speedwave/pull/430) surfaced 11 tracked follow-ups ([#431–#441](https://github.com/speednet-software/speedwave/issues/431)). Notable: silent message drop on session race ([#431](https://github.com/speednet-software/speedwave/issues/431), P2) and plugin tmpfs size configurability ([#435](https://github.com/speednet-software/speedwave/issues/435), P2).

### Upgrade Notes

* **VM memory on 16 GiB hosts:** `desired_vm_memory_gib` formula change ([#396](https://github.com/speednet-software/speedwave/pull/396)) may reduce VM memory from 12 → 8 GiB on 16 GiB hosts. Monitor and tune manually if needed.
* **Plugin `/tmp`:** tmpfs increased from 64m → 512m for all plugins (follow-up [#435](https://github.com/speednet-software/speedwave/issues/435) to make configurable).
* **MCP spec:** workers now self-declare tool policy via `_meta` per ADR-036 — custom workers must be updated.

## [0.6.1](https://github.com/speednet-software/speedwave/compare/v0.6.0...v0.6.1) (2026-04-01)


### Bug Fixes

* **config:** simplify severity headings in review-plan skill ([186fd35](https://github.com/speednet-software/speedwave/commit/186fd35d254148b53cf4c2d55e1b5e54cfd653a0))
* **docs:** trigger release ([5efe385](https://github.com/speednet-software/speedwave/commit/5efe38552c701bf4e9259e06f2e2c6d1ce622af5))

## [0.6.0](https://github.com/speednet-software/speedwave/compare/v0.5.1...v0.6.0) (2026-03-30)


### Features

* **release:** runtime fixes, Redmine improvements, and plan skills ([#331](https://github.com/speednet-software/speedwave/issues/331)) ([baf8bf8](https://github.com/speednet-software/speedwave/commit/baf8bf83c5a830b433b26613ae6b8589348170ba))

## [0.5.1](https://github.com/speednet-software/speedwave/compare/v0.5.0...v0.5.1) (2026-03-25)


### Bug Fixes

* **ci:** force-push backmerge and ghost commit cleanup ([#293](https://github.com/speednet-software/speedwave/issues/293)) ([#310](https://github.com/speednet-software/speedwave/issues/310)) ([cdb9faa](https://github.com/speednet-software/speedwave/commit/cdb9faa08fd84a0a3fcc1db77974f91ddb99de56))

## [0.5.0](https://github.com/speednet-software/speedwave/compare/v0.4.2...v0.5.0) (2026-03-24)


### Features

* **desktop:** auth UX improvements and v0.4.2 release ([#292](https://github.com/speednet-software/speedwave/issues/292)) ([edb12d1](https://github.com/speednet-software/speedwave/commit/edb12d1b785b60cb86105adde64935f0de6a881e))

## [0.4.2](https://github.com/speednet-software/speedwave/compare/v0.4.1...v0.4.2) (2026-03-24)


### Bug Fixes

* **desktop:** auth overlay blocks only chat, setup regressions, OS prereqs ([#284](https://github.com/speednet-software/speedwave/issues/284)) ([68fef67](https://github.com/speednet-software/speedwave/commit/68fef6709232446e3ee61c777d57036713a63f4b))

## [0.4.1](https://github.com/speednet-software/speedwave/compare/v0.4.0...v0.4.1) (2026-03-24)


### Bug Fixes

* **desktop:** setup screen regression and wizard dead-end after v0.4.0 update ([#278](https://github.com/speednet-software/speedwave/issues/278)) ([ead2aad](https://github.com/speednet-software/speedwave/commit/ead2aad7627fd2f8adfb5469e04208ee24176162))

## [0.4.0](https://github.com/speednet-software/speedwave/compare/v0.3.3...v0.4.0) (2026-03-23)


### Features

* **runtime:** OS prerequisite checks, container recovery, and adaptive memory ([#257](https://github.com/speednet-software/speedwave/issues/257)) ([b4577d6](https://github.com/speednet-software/speedwave/commit/b4577d699551e98401c37c0f431e15580e03d0cd))

## [0.3.3](https://github.com/speednet-software/speedwave/compare/v0.3.2...v0.3.3) (2026-03-20)


### Bug Fixes

* **e2e:** repair broken selectors and macOS clean_state after Tailwind migration ([#238](https://github.com/speednet-software/speedwave/issues/238)) ([f798226](https://github.com/speednet-software/speedwave/commit/f798226171fc71c6bc49d66dddb5af2fd79b270f))

## [0.3.2](https://github.com/speednet-software/speedwave/compare/v0.3.1...v0.3.2) (2026-03-20)


### Bug Fixes

* **ci:** fix Windows CLI build, tag creation, backmerge conflicts, and release-please label parsing ([#229](https://github.com/speednet-software/speedwave/issues/229)) ([338dec5](https://github.com/speednet-software/speedwave/commit/338dec5bf4d6f35014f46749fe4c151165a6304f))

## [0.3.1](https://github.com/speednet-software/speedwave/compare/v0.3.0...v0.3.1) (2026-03-20)


### Bug Fixes

* **ci:** fix gitflow pipeline — tag-aware checkout, version sync, backmerge automation ([#221](https://github.com/speednet-software/speedwave/issues/221)) ([fc7f22a](https://github.com/speednet-software/speedwave/commit/fc7f22ae098d227da314f5b551b0e23ceecf2746))

## [0.3.0](https://github.com/speednet-software/speedwave/compare/v0.2.0...v0.3.0) (2026-03-20)


### Features

* release — docs sync, Lima memory fix, plugin system, Swift CI alignment ([#215](https://github.com/speednet-software/speedwave/issues/215)) ([b7b045d](https://github.com/speednet-software/speedwave/commit/b7b045d576547476d5542c5cd23bc57c7d8e5020))
* release — plugin system, Tailwind migration, chat UI, security hardening ([#203](https://github.com/speednet-software/speedwave/issues/203)) ([4155156](https://github.com/speednet-software/speedwave/commit/415515630b159bf7da6eddbcf3bab3b377e8e0c9))
* **runtime:** plugin system, transactional project switching, streaming chat UI, security hardening ([#134](https://github.com/speednet-software/speedwave/issues/134)) ([8dc90cb](https://github.com/speednet-software/speedwave/commit/8dc90cb9c3d307eddb1fc9193d058f83845a971d))


### Bug Fixes

* **ci:** reset release-please manifest to 0.0.1 for clean 0.1.0 release ([#162](https://github.com/speednet-software/speedwave/issues/162)) ([0802a35](https://github.com/speednet-software/speedwave/commit/0802a350bd28370802874cb300f5abcd67f92ce8))
* **ci:** set last-release-sha to v0.0.1 tag to reset version to 0.1.0 ([#160](https://github.com/speednet-software/speedwave/issues/160)) ([6e1a6a7](https://github.com/speednet-software/speedwave/commit/6e1a6a7bb7f2ce91e327fda57e502c56719bef86))
* **ci:** sync claude.yml with dev — allowlist guard, remove redundant permissions ([#129](https://github.com/speednet-software/speedwave/issues/129)) ([24e879a](https://github.com/speednet-software/speedwave/commit/24e879a5ba7698a379805f8e28527307371def2a))
* **ci:** use login allowlist for Claude Code Review trigger ([#89](https://github.com/speednet-software/speedwave/issues/89)) ([8cce77e](https://github.com/speednet-software/speedwave/commit/8cce77e1b27e71f8c6ff80d6987ab502bafa193c))
* **deps:** sync desktop dependencies from dev — Angular 21.2.4, Express 5, audit fixes ([#132](https://github.com/speednet-software/speedwave/issues/132)) ([8bfd1b5](https://github.com/speednet-software/speedwave/commit/8bfd1b53517723d6051eb254948f953114ded0ea))

## [0.2.0](https://github.com/speednet-software/speedwave/compare/v0.1.0...v0.2.0) (2026-03-18)


### Features

* release — plugin system, Tailwind migration, chat UI, security hardening ([#203](https://github.com/speednet-software/speedwave/issues/203)) ([4155156](https://github.com/speednet-software/speedwave/commit/415515630b159bf7da6eddbcf3bab3b377e8e0c9))

## [0.1.0](https://github.com/speednet-software/speedwave/compare/v0.0.1...v0.1.0) (2026-03-15)


### Features

* **runtime:** plugin system, transactional project switching, streaming chat UI, security hardening ([#134](https://github.com/speednet-software/speedwave/issues/134)) ([8dc90cb](https://github.com/speednet-software/speedwave/commit/8dc90cb9c3d307eddb1fc9193d058f83845a971d))


### Bug Fixes

* **ci:** reset release-please manifest to 0.0.1 for clean 0.1.0 release ([#162](https://github.com/speednet-software/speedwave/issues/162)) ([0802a35](https://github.com/speednet-software/speedwave/commit/0802a350bd28370802874cb300f5abcd67f92ce8))
* **ci:** set last-release-sha to v0.0.1 tag to reset version to 0.1.0 ([#160](https://github.com/speednet-software/speedwave/issues/160)) ([6e1a6a7](https://github.com/speednet-software/speedwave/commit/6e1a6a7bb7f2ce91e327fda57e502c56719bef86))
* **ci:** sync claude.yml with dev — allowlist guard, remove redundant permissions ([#129](https://github.com/speednet-software/speedwave/issues/129)) ([24e879a](https://github.com/speednet-software/speedwave/commit/24e879a5ba7698a379805f8e28527307371def2a))
* **ci:** use login allowlist for Claude Code Review trigger ([#89](https://github.com/speednet-software/speedwave/issues/89)) ([8cce77e](https://github.com/speednet-software/speedwave/commit/8cce77e1b27e71f8c6ff80d6987ab502bafa193c))
* **deps:** sync desktop dependencies from dev — Angular 21.2.4, Express 5, audit fixes ([#132](https://github.com/speednet-software/speedwave/issues/132)) ([8bfd1b5](https://github.com/speednet-software/speedwave/commit/8bfd1b53517723d6051eb254948f953114ded0ea))

## Changelog
