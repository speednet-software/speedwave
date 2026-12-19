# ADR-127: Browser actions and consents (P3)

> **Status:** Proposed
> **Date:** 2026-12-18
> **Context:** RM-87441, stage 2 of the browser integration (Epic RM-86955). Stage 1 lets the agent read the tabs the person added (`view`, [ADR-125](ADR-125-page-reading-and-data-protection.md)) and follow links on allowed sites (`browse`, [ADR-126](ADR-126-browser-browsing-level.md)). This ADR records the third level, `act`: clicking, typing, choosing options, pressing keys, hovering, waiting, answering page dialogs, uploading project files, stepping through the history and closing a tab the person added, in the person's signed-in browser, with the person's consent. The details live in the amendments of 2026-12-18 to [ADR-122](ADR-122-browser-mcp-endpoint-in-the-desktop-process.md), [ADR-124](ADR-124-browser-protocol-contract-between-repositories.md), [ADR-125](ADR-125-page-reading-and-data-protection.md), [ADR-076](ADR-076-mdm-enforceable-otlp-telemetry.md) and [ADR-108](ADR-108-access-policy-in-the-hub-and-read-only-mode.md); this ADR names the architecture, the security trade-offs and the risks once.

## Context

- Stage 1 has no input code: `BrowserLevel` had `View` and `Browse` only, the protocol had only the one-phase `op.call`, and the extension sent `Input.dispatchMouseEvent` only as `mouseWheel`.
- The scenarios stage 2 serves: a Jira status change and a comment with a PR link; an internal form filled from a message; a label on 10 issues; Excel online cells filled from Jira data.
- An action runs under the person's own browser profile, cookies and sessions. A page the agent reads can carry instructions (prompt injection); no filter in the model removes that.
- The hub decides allow or deny per tool and has no confirmation outcome ([ADR-108](ADR-108-access-policy-in-the-hub-and-read-only-mode.md) decision 1). SPEED-513 proposed a confirmation gate in the hub for every integration and was declined on 2026-11-13: for those integrations the container is the boundary. The browser the agent acts in is outside the container.

## Decision

1. **A third level, `act` ("Browse and act"), never the default.** The default stays `browse`. Read-only of the project, an integration or the organization makes the effective level `view` ([ADR-108](ADR-108-access-policy-in-the-hub-and-read-only-mode.md), amendment of 2026-12-18). The project settings add `consent` (`careful`, the default, or `relaxed`), `trusted` per exact site (default `false`), `sensitive_pages` (host and path patterns) and `show_actions` (default `true`); unknown values are refused (`crates/browser-policy/src/settings.rs`). The organization limits the level, the relaxed mode, trusted sites and adds sensitive pages with the `browser` key of `managed-config.json`, which only tightens ([ADR-076](ADR-076-mdm-enforceable-otlp-telemetry.md), "The `browser` key").
2. **Two phases; Desktop decides and journals.** Every act operation goes `op.prepare`, `op.prepared`, then `op.commit` or `op.cancel` ([ADR-124](ADR-124-browser-protocol-contract-between-repositories.md), amendment "page actions at the act level"). The extension classifies the action and its target (`browser-extension/src/sw/classify.ts`) and reports the kind, a user step, the origins and the basis and action digests (amendment "basis digest, classifier and sensitive pages"). Desktop decides with `ProjectConsents` (`crates/browser-policy/src/consent.rs`), asks the person when the rules say so, checks that the answer names the prepared action's digest, writes `action.decided` to the journal and only then sends `op.commit` ([ADR-122](ADR-122-browser-mcp-endpoint-in-the-desktop-process.md) amendment point 2, [ADR-125](ADR-125-page-reading-and-data-protection.md) amendment "the journal and the reads of the act level"). At commit the extension classifies again and refuses a changed page with `TARGET_CHANGED`; a commit without a matching prepare sends no input event. A click point covered by another element (an overlay, a banner) is `TARGET_OBSCURED`, and `NOT_PREPARED`, `PREPARE_EXPIRED`, `TARGET_CHANGED` and `TARGET_OBSCURED` each get their own text from Desktop (`decide.rs::failure`, RM-87493). Typing, a select and a key press that fail after the first text or key event reached the page are `INPUT_UNCONFIRMED`, which Desktop answers like an action whose result did not arrive: read the page before repeating it, so a task consent does not carry the same text into another field.
3. **The consent window is in the Chrome side panel.** Desktop sends `consent.request` naming a prepared action; the extension shows it only when it holds that action with that digest and builds the window from its own prepared action, never from Desktop's text and never in the page[^1]: "Agent wants to: ...", "Site: ... · Project: ...", the whole text to type or address to open, the context of a submit or delete, the files of an upload. Answers: "Deny", "Allow once", "Allow on this site until the task ends" (not for a delete). Desktop shows only a system notification without page data. Answering in Desktop or in a terminal is out of scope.
4. **Consent rules.** `careful` asks at the first action on a site in the task, a plain click included; `relaxed` asks only for typing, submitting, deleting and uploading; a trusted site asks only for a delete, a history step, closing a tab the person added and a flow of point 6 (user steps are never a request); a delete always asks "once". "Allow once" binds to the action digest (tool, tab, element, arguments and the basis with the form state) and is used up by the first commit; another action on the tab drops what was prepared there. "Until the task ends" covers every kind but delete on one origin for 15 minutes and is shared by the conversations of the project (one browser session per project). A request waits up to 10 minutes; after 90 s the call returns `CONSENT_PENDING` with the spec's text, and a repeated call with the same arguments meets the same request by digest. Going back, forward, reloading and closing a tab the person added always ask until a task consent. Lowering the level cancels prepared actions and consents.
5. **User steps.** Password fields and forms with them, one-time codes, payments and cards, CAPTCHAs, granting access (OAuth), creating tokens, keys, secrets, OAuth applications and invitations (Polish and English dictionaries), "Show password", actions on the built-in credential pages (GitLab, GitHub, Atlassian, Azure DevOps) and on the sensitive pages of the project and the organization return `USER_STEP` with a reason and never open a consent window. A field that was a password field stays one after it turns into a text field. `HUMAN_TAKEOVER_REQUIRED` stays reserved.
6. **Flow rule (RM-87117).** Desktop remembers the origins the session read, frames included (`frame_origins`), and the origins of the tabs whose titles `listTabs` returned (`Session::read_titles`). Typing, submitting, uploading or an address the agent built on another origin after a read asks, also on a trusted site; a task consent covers the flow only for the reads it was given over. In a project with a PII policy every address the agent builds asks, with the full address in the window; below the act level, which has no consent, such an address is refused (`decide.rs::decide`, `URL_NOT_FROM_PAGE` with a text that names a link or the Browse and act level).
7. **Visibility.** With "Show what the agent does" on, the extension brings the tab to the front (`Page.bringToFront`[^2]), outlines the target (`Overlay.highlightNode` with `showInfo: false`), marks the click point (`Overlay.highlightRect`[^3]), waits 300 ms, measures again and checks with a hit test that the point lands on the target before `mousePressed` and before `mouseReleased`; with it off the action runs in the background with `Emulation.setFocusEmulationEnabled`[^4]. The panel describes the running action ("Typing 14 characters in "Comment"") and never shows the typed text. `DOM` events are never read ([ADR-125](ADR-125-page-reading-and-data-protection.md), amendment "page actions at the act level").
8. **Stop.** Stop in the Chrome panel and a new Stop at the session in Desktop (`session.stop`) halt every action of the project's session; resuming is a gesture in the Chrome panel only. A stop drops prepared actions and keeps task consents.
9. **Upload.** Paths are relative to the project; Desktop refuses links out of the project, files with more than one hard link, credential files and more than 10 MiB in one upload, checks the path the opened handle has, and hands the extension only a copy it writes after the decision ([ADR-122](ADR-122-browser-mcp-endpoint-in-the-desktop-process.md) amendment point 3). The extension never takes a path from the agent.
10. **Untrusted-content markers.** Every page string of a result sits between `<untrusted-page-text-N>` markers with a fresh nonce from Desktop ([ADR-125](ADR-125-page-reading-and-data-protection.md), amendment "untrusted-content markers").
11. **Capability `level.act`.** The extension announces `CAPABILITY_LEVEL_ACT` in `ext.hello` (`browser-extension/src/sw/link.ts`). Desktop opens or moves a session to `act`, and sends any act frame, only on a link that announced it; an act tool over an older extension gets `UPDATE_EXTENSION`, and while sensitive pages are set an older extension reads no page at all. No feature flag beyond `Feature::Browser`.
12. **This ADR does not reverse the decline of SPEED-513 in the hub.** `decideAccess` keeps two outcomes, allow and deny; the hub gets no `confirm` outcome, no switch and no consent for any other integration. The act tools carry `readOnlyHint: false`, so the hub's read-only gate blocks them like any write. The consents are decided in Desktop for the browser integration only, because its actions run in the person's browser outside the container, where the reason for the decline does not apply. A confirmation gate for the other integrations is still SPEED-513's question.

## Security loosenings

Each with Kamil P's decision of 2026-12-18 (spec of RM-87441, "Bezpieczeństwo"):

- **Relaxed mode:** plain clicks run without consent, so an action that looks like a plain click (a Jira status, an icon, a label outside the dictionaries) runs without asking. Off by default; the organization can block it.
- **Trusted site:** typing and submitting on that site run without consent, so page content can lead the agent to act there without a checkpoint. Off by default, set only by the person in Desktop, only on an exact site; the organization can block it.
- **Upload:** a project file leaves for the page. Project files are already reachable from the container through its open egress; what is new is a host process reading the file, and the path check in Desktop is the boundary.
- **Background work** (with `show_actions` off): actions in tabs the person is not watching.
- **Detokenized values** are typed into forms on allowed sites with consent (intended); an address the agent builds under a PII policy always asks.

## Deviations decided on the branch

- **Task consent of 15 minutes for every caller.** The spec gives 30 minutes in Desktop chat and 15 for the CLI; the endpoint has one bearer per project and cannot tell them apart, so every caller gets the shorter one (`consent.rs::TASK_CONSENT`). It stays until a call can be correlated with a chat tab (out of scope).
- **No read of credential and sensitive pages at any level.** The spec says the agent does not read them at the Browse level; `readPage` and `screenshot` refuse them with `USER_STEP` at `view` too (ADR-124, amendment "basis digest, classifier and sensitive pages", point 6).
- **No upload from a project inside WSL.** A project directory that is a WSL path (`\\wsl.localhost\...`, `\\wsl$\...`, the `\\?\UNC\` forms, with either slash) is refused with a text that says why: from Windows, Desktop cannot resolve reliably where a link in such a path leads (`.claude/rules/cross-platform.md`: never `canonicalize` a WSL UNC path), so it cannot check that the file stays in the project. Desktop classifies the path, and the path `canonicalize` resolves it to (a drive letter mapped to `\\wsl$\...` or a junction into WSL), with the runtime's `is_wsl_unc`, which reads `\` and `/` as separators; the protocol accepts no path that starts with two separators ([ADR-124](ADR-124-browser-protocol-contract-between-repositories.md), amendment "page actions at the act level").
- **A built address under a PII policy below the act level is refused.** The spec asks for consent for every such address; the Browse level has no consent, so Desktop refuses it there instead of letting it through. Amended 2026-12-19 (RM-87493, ADR-126 amendment of that date, item 5): in ask mode a built address to a site outside the list goes to the site prompt in the panel, which shows the whole address and is the consent, at the Browse level too; a built address on a listed site without `build_urls` stays refused there.
- **Staged upload copies.** The extension gets a copy Desktop writes after the decision, not the project path, so a file swapped after the check does not reach Chrome; the copies are bounded per project and removed with the session.

## Residual risks

Accepted in the spec:

- Prompt injection within the allowed sites and the consents given.
- The dictionaries do not know every label.
- Consents are shared by the conversations of a project.
- A page sees its visibility change during a background action.
- The target can be swapped between the second hit test and the release; `mousedown` has already reached the page.
- A token in an unknown format reaches the model.
- An Office Script the agent runs can change the workbook and send data out (without consent in the relaxed mode and on a trusted site). Speedwave does not delete the scripts the agent created; the tool descriptions and the skill tell the model to delete them.
- Microsoft single sign-on signs in a separate profile on a Mac under MDM.

Found on the branch:

- A delete button that the classifier reports as `interact` (a label outside the dictionaries, no telling id or class) is not a delete for the consent rules, so "a delete always asks once" does not hold for it: it runs without asking in the relaxed mode, on a trusted site and under a task consent.
- A project's PII keywords are replaced as plain substrings, so a keyword can change the marker name or the nonce and make a block look unclosed ([ADR-125](ADR-125-page-reading-and-data-protection.md), markers amendment point 1).
- A result over Claude Code's 50 000-character limit is saved to a file with a preview that can end before the end marker (markers amendment point 5).
- Look-alike letters of other scripts in the marker name are not neutralised; they do not carry the nonce and do not close the block (markers amendment point 3).
- The focus check inside out-of-process frames is not verified in a real Chrome: if the tab session's AX tree does not mark the frame element as focused, typing into such frames is refused.
- Typing key by key where a field does not take inserted text (Excel online cells) is not verified in a real Chrome.

## Consequences

- The integration still needs a running Desktop, and one browser session per project and profile (RM-87470).
- Each action costs two frames more than a stage 1 operation and, where the rules ask, a person's answer; the number of prompts in real tasks is measured before merge (`browser-extension/test/manual/act-acceptance.md`).
- The journal holds each decision with its source and the action digest, never values, element names, file names or page paths.
- CI has no real Chromium for the extension; the CDP behaviour on real pages, Brave and Edge are manual checks before merge (`browser-extension/test/manual/act-acceptance.md`).

## Alternatives rejected

- **Actions as more `op.call`s with the consent only in the extension.** The decision and its record would sit in the extension, which Desktop cannot check, and a consent could not be bound to what Desktop journals.
- **A confirmation outcome in the hub.** It reopens SPEED-513 for every integration, and the hub sees the whole `execute_code` run, not the page an action targets.
- **The consent window in Desktop chat.** Desktop cannot correlate a tool call with a chat tab, and the person acts in Chrome; out of scope for stage 2.

## References

[^1]: Chrome side panel API: an extension hosts its own page in the browser's side panel, next to the page's content: https://developer.chrome.com/docs/extensions/reference/api/sidePanel

[^2]: Chrome DevTools Protocol, `Page.bringToFront`: https://chromedevtools.github.io/devtools-protocol/tot/Page/#method-bringToFront

[^3]: Chrome DevTools Protocol, `Overlay.highlightRect` and `Overlay.highlightNode`: https://chromedevtools.github.io/devtools-protocol/tot/Overlay/

[^4]: Chrome DevTools Protocol, `Emulation.setFocusEmulationEnabled`: https://chromedevtools.github.io/devtools-protocol/tot/Emulation/#method-setFocusEmulationEnabled
