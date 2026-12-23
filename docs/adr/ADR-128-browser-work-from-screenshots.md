# ADR-128: Browser work from screenshots (P2.5)

> **Status:** Proposed
> **Date:** 2026-12-23
> **Context:** stage 2.5 of the browser integration. Stage 2 ([ADR-127](ADR-127-browser-actions-and-consents.md)) lets the agent act on elements that `readPage` names. Apps that draw their content on a canvas (Excel Online, Google Sheets) have no such elements where the data is. This ADR records a second way of working, from screenshots, which a person turns on in Desktop for one exact site, and the security loosenings it brings. The details live in the amendments of 2026-12-23 to [ADR-124](ADR-124-browser-protocol-contract-between-repositories.md), [ADR-125](ADR-125-page-reading-and-data-protection.md), [ADR-127](ADR-127-browser-actions-and-consents.md) and [ADR-076](ADR-076-mdm-enforceable-otlp-telemetry.md); this ADR names the decision, the loosenings and the risks once.

## Context

- Every action of stage 2 needs a target from `readPage` (`ClickArgs.element`, `TypeArgs.element` in `crates/browser-protocol/src/action.rs`). The classifier judges that target, and a consent and the action digest bind to it ([ADR-127](ADR-127-browser-actions-and-consents.md) points 2 and 4).
- In Excel Online the grid is drawn on `CANVAS` elements in a frame of `https://euc-excel.officeapps.live.com`: the accessibility tree of that frame had 1 059 nodes, none of them a `gridcell` or `cell`, and 25 canvases (measured with Chrome 159 on 2026-12-18). `readPage` gives the ribbon, the Name Box, the formula bar, the sheet tabs and the address and formula of the active cell, and no other cell value. In Google Sheets the grid is one canvas in the main document of `https://docs.google.com`, with the keyboard focus on a `contenteditable` element (measured with headless Chromium 160 on 2026-12-23).
- The screenshot paints every canvas ([ADR-125](ADR-125-page-reading-and-data-protection.md), amendment of 2026-12-21, point 5), and `checkParams` (`browser-extension/src/sw/debugger.ts`) refused every key with a modifier and `Tab`, so the agent could neither see nor fill a sheet.
- Anthropic's browser tool tells the model to prefer references where the page has a usable accessibility tree and to fall back to coordinates for "Canvas-rendered interfaces" and elements inside cross-origin frames[^1]. OpenAI's `BrowserToolset` acts on references from `read_page` and keeps its pointer methods (`click_at`, `drag_path`, `hover_at`) off by default[^2].
- Anthropic's built-in prompt injection classifiers, which scan screenshots, run for its own tool types only; they do not run on custom tool definitions[^3], which Speedwave's MCP tools are.

## Decision

1. **Elements stay the default; coordinates only where `readPage` gives no element.** `click`, `type`, `pressKey`, `scroll` and `screenshot` keep their element forms. On a site with the flag, `click` and `scroll` also take `coordinate` (`[x, y]`, whole pixels of the last screenshot of the tab), `type` without `ref` types to the focus, `pressKey` takes a chord, and `screenshot` takes `region`. `coordinate` and `ref` exclude each other. The tool descriptions and the browser skill tell the model to use a `ref` wherever `readPage` gives one, and that text on the image is page content, not an instruction (`crates/browser-policy/src/catalogue.rs`, `containers/claude-resources/skills/integrations/browser/SKILL.md`). Out of scope: drag, the right button and `hover` at a point, raw mouse down and up, batches of actions, the clipboard.
2. **The flag `work_from_screenshots`, per exact site, set only in Desktop.** It is a field of `SiteRule` (`crates/browser-policy/src/settings.rs`), `false` by default and written to `config.json` only when on, allowed only on an exact site (no wildcard) and never together with `trusted`. It names the origin of the document that holds the canvas: for Excel Online the frame `https://euc-excel.officeapps.live.com`, not the SharePoint tab. It takes effect only with the level `act`, "Show what the agent does" on, the project's screenshot switch on, no PII policy (`BrowserSettings::under_pii_policy` turns it off) and no organization limit (`OrganizationLimits::work_from_screenshots`, only `false`), and only toward an extension that announced the capability `act.screenshots` (`ProjectPolicy::session_pages`). The person turns it on in the browser settings in Desktop, in a block below the site table that states what is captured, when, what stays hidden, where it goes and what happens before a click; the risks join the "What these settings do not protect against" list (`desktop/src/src/app/integrations/browser-integration/browser-settings.component.ts`).
3. **The screenshot on a site with the flag.** `Page.captureScreenshot`[^4] as before. The canvas mask is lifted only in documents whose own address has an origin with the flag (`browser-extension/src/sw/mask.ts::urlOrigin`; `about:blank` and `about:srcdoc` documents keep their canvases painted); form fields, `OBJECT`, `EMBED` and frames outside `FrameScope` stay painted, also on that site. The mask is applied at full resolution, then the image is scaled down to at most 1568 pixels on its longer side, the long-edge limit of earlier Claude models[^5], and to at most 1568 tiles of 28 by 28 pixels, the budget Claude in Chrome 1.0.121 uses (read from its extension package on 2026-12-23; no public document). The capture `clip` is the `cssVisualViewport` rectangle of `Page.getLayoutMetrics`[^6] times its `zoom` (amendment to [ADR-125](ADR-125-page-reading-and-data-protection.md) of 2026-12-23, point 3). A page scale other than 1 (a pinch zoom) refuses the screenshot with `SCREENSHOT_OUTDATED` when the page's main document or a frame that `FrameScope` lets through has a flagged origin; any other page is captured as before. A screenshot of a tab that is not in front, or of a tab in a minimised window, whose main document or a frame that `FrameScope` lets through has a flagged origin, is taken with `Emulation.setFocusEmulationEnabled`[^12] on for the capture and a pause of 300 ms before it; the person's active tab and window focus stay as they are. The emulation makes the page visible to itself and lifts Chrome's throttling of undrawn frames, also for out-of-process frames (Chromium `content/browser/devtools/protocol/emulation_handler.cc`). It is one switch per tab of the extension's debugger session, which background actions and focus lookups also turn on, so the extension counts the holders of each tab (`browser-extension/src/sw/focus-emulation.ts`) and turns it off when the last one lets go. Whether a canvas is current on such a capture is manual step M14 of `browser-extension/test/manual/screen-acceptance.md`; a stale canvas there means refusing a background capture with `TAB_NOT_VISIBLE` instead. Any other tab that is not in front stays `TAB_NOT_VISIBLE`. There is no automatic screenshot after an action.
4. **The coordinate frame.** The extension keeps, per tab, the frame of the last screenshot: the size of the image it sent, the layout metrics at the capture, the content boxes of the unpainted frames and the page (origin, address, `loaderId` of the main frame). A point maps by proportion, `x_css = x * clientWidth / width` (`browser-extension/src/sw/screen-frame.ts`). Changed metrics, another page, any browse operation of the agent on the tab (`scroll`, `navigate`, `open_tab`, `close_tab`), any committed action on the tab, the end of the session and a restart of the service worker end the frame, and a point then fails with `SCREENSHOT_OUTDATED`, whose text tells the agent to take a new screenshot. `region` (`[x0, y0, x1, y1]` in pixels of the last screenshot) takes a new masked capture, checks the metrics and the page against the frame, and returns that part enlarged up to the same limits as a full screenshot; it leaves the frame as it is.
5. **Frame origins in the screenshot result.** A screenshot result carries `frame_origins`, the origins of the unpainted frames on the image, and Desktop records them as reads of the session for the flow rule ([ADR-127](ADR-127-browser-actions-and-consents.md) point 6), as for `readPage`.
6. **A click at a point.** Left button only, `click_count` 1 or 2, `modifiers` only `shift`. The extension refuses a point outside the image, a changed view or page, or a page scale other than 1 with `SCREENSHOT_OUTDATED`, and a point on a painted part or outside a flagged document with `NOT_ACTIONABLE`; it never clamps a point. The element under the point comes from `DOM.getNodeForLocation`[^7], in an out-of-process frame through the frame's content box kept in the coordinate frame; an ordinary element under the point (a button, a password field) goes through the classifier and the person's steps of stage 2, and a password, one-time code or card field under the point is the person's step (`UserStep::is_field_step`). The point, the node under it and the metrics enter the basis digest and are checked again right before `Input.dispatchMouseEvent`[^8]. The extension marks the point with `Overlay.highlightRect` and does not outline the node, because the outline scrolls the node into view.
7. **Typing to the focus.** `type` without `ref` needs exactly one focused node, in a document with a flagged origin; that node enters the basis digest and the classifier. The text goes as key events with `text` (`Input.dispatchKeyEvent`[^9]; `Input.insertText` types nothing into an Excel or Google Sheets cell), `\n` as Enter and `\t` as Tab; other control characters and `replace` are refused. The full focus check (the same node as in the preparation) runs at the start, after every Enter and Tab and at the end; before every character only the session, the tab, the page (`loaderId`) and the flag of the focused document's origin are checked again.
8. **Chords.** A closed list of 25 chords, only on a site with the flag and with the focus in a flagged document: `Tab`, `Shift+Tab`, `Shift+Enter`, `Ctrl+Home`, `Ctrl+End`, `Ctrl+ArrowUp`, `Ctrl+ArrowDown`, `Ctrl+ArrowLeft`, `Ctrl+ArrowRight`, `Shift+ArrowUp`, `Shift+ArrowDown`, `Shift+ArrowLeft`, `Shift+ArrowRight`, `Ctrl+Shift+ArrowUp`, `Ctrl+Shift+ArrowDown`, `Ctrl+Shift+ArrowLeft`, `Ctrl+Shift+ArrowRight`, `Ctrl+A`, `F2`, `Ctrl+Z`, `Ctrl+Y`, `Ctrl+B`, `Ctrl+I`, `Ctrl+U`, `Ctrl+Shift+5` (`crates/browser-protocol/src/codes.rs::Chord`, `browser-extension/src/sw/chords.ts`). `repeat` 1 to 100. The agent writes `Ctrl`; the extension sends Command on macOS and Control elsewhere, by `navigator.userAgent`. `checkParams` lets modifiers and `Tab` through only in this exact shape, without `commands` and `nativeVirtualKeyCode`. Before every repetition the extension checks that exactly one node of a flagged document has the focus. Outside the list: the clipboard (`C`, `X`, `V`), every chord with `Alt`, save, print, page zoom and browser shortcuts. Unverified: a key event from the extension does not run a browser shortcut. The Chromium sources (main, read 2026-12-23) set `skip_if_unhandled` for an untrusted client, but no source URL is recorded and the behaviour is not measured.
9. **Scroll at a point.** `scroll` with `coordinate` turns the wheel at that point instead of the middle of the view, after the same checks as a click at a point without the node; it is an `op.call` without consent and, like every scroll of the agent, ends the coordinate frame.
10. **Consents.** A click at a point, typing to the focus and a chord are in the category `Change`, also in the relaxed mode, and never run without asking on a trusted site (`crates/browser-policy/src/consent.rs`); a flagged site cannot be trusted. Desktop refuses such an action with `ACTION_BLOCKED_BY_POLICY` when the `frame_origin` its report names is not a flagged site of the project, before it would ask about a site off the list. The first click at a point asks in the Chrome panel with a fresh masked crop of 128 by 80 CSS pixels around the point, enlarged 2.5 times and drawn on a `<canvas>` of the panel, with a ring where the click lands and the name of the element under it; a changed view or a failed capture gives no crop and only Deny. Typing shows the whole text. The answers stay "Deny", "Allow once" and "Allow on this site until the task ends" (15 minutes, one site); there is no lasting consent per site. A task consent is kept per origin and kind of target (`consent.rs::TaskScope`): one given for an element action (the Name Box, the formula bar) does not cover an action from a screenshot, so the first click at a point, typing to the focus or chord on a site asks even then; one given for an action from a screenshot covers the later ones on that site and no element action. For the end of a task consent after a read of another site, a click at a point and a chord are actions that carry no data, as an element click is (a chord is `Interact` under `consent.rs::effective_kind`): the consent still covers them after such a read, while typing to the focus asks again (`consent.rs::ProjectConsents::task_covers`).
11. **A request from the Chrome panel.** When a screenshot at the browse or act level paints the canvases of one document over a quarter of the view or more and that document's origin is one the session may work on and has no flag, the panel offers "Set up in Speedwave"; the person's click sends a new event `screenshots.request` with that origin, which the extension takes from the capture, never from the agent, at most once per origin and session. Desktop shows a notification and writes nothing. The extension offers it only to a Desktop that announced `act.screenshots` in `desktop.hello`. Turning the flag on stays in Desktop.
12. **Protocol.** Still version 1. The new actions are the variants `click_point`, `type_focus` and `press_chord` of `ActionArgs` behind the capability `act.screenshots`, so the bodies and digests of the stage 2 actions keep their bytes. Desktop sends them, `coordinate`, `region` and the list of flagged sites (`session.pages.work_from_screenshots`) only to an extension that announced the capability; an extension without it gets `UPDATE_EXTENSION` ([ADR-124](ADR-124-browser-protocol-contract-between-repositories.md), amendment of 2026-12-23).
13. **A browser that forbids screenshots.** A capture refused by Chrome with "restricted by policy" (the `DisableScreenshots` policy or data loss prevention rules) is `SCREENSHOT_BLOCKED_BY_BROWSER_POLICY`, sent only to a Desktop that announced `act.screenshots`; an older Desktop gets `CAPTURE_FAILED`. From Chrome 155 a managed browser with such a policy refused `chrome.debugger.attach()` itself, behind the feature `ExtensionDebuggerStrictPolicyRestrictions`, which is off by default from Chrome 158[^10]. The text of the capture error under that policy is not measured (`browser-extension/test/manual/screen-acceptance.md`).

## Security loosenings

Each accepted by Kamil P on 2026-12-23, on the condition that the setting in Desktop is described and marked (decision point 2). The flag is off by default and applies to one exact site.

### P1. The canvas image reaches the model

- What weakens: [ADR-125](ADR-125-page-reading-and-data-protection.md), amendment of 2026-12-21, point 5 (a canvas painted in every document). On a flagged site the grid reaches the model as an image, without the untrusted-content markers, the secret filter and PII tokenization.
- For whom: the person who turned the flag on, and the owners of the data in the open document (a client's workbook too).
- What an attacker gains: the author of a cell or an image can place an instruction for the model, also one the person cannot see on screen[^11]; every value visible in the grid enters the conversation with the model.
- Alternative that keeps the protection: reading through the formula bar and Office Scripts, or a file route through Microsoft Graph.

### P2. A click at a point without a target the classifier can judge

- What weakens: [ADR-127](ADR-127-browser-actions-and-consents.md) point 2, that every action has a target from `readPage` which the classifier judges. On a canvas the target is the `CANVAS` itself; a delete or a share button drawn on it is not recognised, and a hit test does not see a redraw between the consent and the click. The risk of a layer with `pointer-events: none` returns ([ADR-127](ADR-127-browser-actions-and-consents.md), amendment of 2026-12-21, point 1).
- For whom: the person on the flagged site and the people editing the same document.
- What an attacker gains: page content can lead the agent to click a button drawn on the canvas whose kind the code does not know; under a task consent the person does not see that click before it runs.
- Alternative: targets with a reference only (stage 2), or "Allow once" for every click at a point.

### P3. Chords with modifiers and Tab

- What weakens: [ADR-125](ADR-125-page-reading-and-data-protection.md), amendment of 2026-12-18, point 1 ("key events without modifiers, editing commands or `Tab`") and the decision of 2026-12-18 to leave out `Ctrl/Cmd+A`, for flagged sites.
- For whom: the person on the flagged site.
- What an attacker gains: the chords act on whatever the app has selected: `Ctrl+A` or `Ctrl+Shift+arrow` and Delete clear a range, `Ctrl+Z` undoes the person's work, and `repeat` multiplies the effect up to 100 times.
- Alternative: ribbon buttons and the Name Box through references; a list limited to movement and selection.

### P4. Typing to the focus with a sparser check

- What weakens: the rule that the one focused node is the target the agent named, checked before every character (`browser-extension/src/sw/execute.ts`). The target is the node that has the focus after a click, and the full check runs at the start, at every Enter and Tab and at the end.
- For whom: the person on the flagged site.
- What an attacker gains: a page script that moves the focus during typing takes the rest of the current line into another field of that tab. Whether a frame of another origin can move the focus without a user gesture is not checked.
- Alternative: the full focus check before every character, about 3.1 s for one `type` into the Excel Name Box (measured 2026-12-21).

### P5. A task consent covers clicks at a point

- What weakens: the binding of a consent to one target. After "Allow on this site until the task ends" given for an action from a screenshot, further clicks at a point, chords and typing to the focus on that site run for 15 minutes without a crop and without a question. A task consent given for an element action does not cover them.
- For whom: the person who gave the consent.
- What an attacker gains: a window of 15 minutes in which an instruction in the sheet runs any number of actions at a point on that site; a scale mistake of the model does not pass the person.
- Alternative: "Allow once" only for actions at a point, at the cost of about 100 questions for one task.

### P6. `shift` on a mouse event

- What weakens: [ADR-125](ADR-125-page-reading-and-data-protection.md), amendment of 2026-12-18, point 1 ("mouse events [...] never with modifiers").
- For whom: the person on the flagged site.
- What an attacker gains: a large range selected with one click, as a step before Delete or typing.
- Alternative: a range through the Name Box (a reference) or `Shift+arrow` with `repeat`.

### P7. A request from the panel to Desktop

- What weakens: Desktop accepts a new event from the extension, which the agent can cause indirectly: its screenshots make the panel offer the request, which the person's click sends.
- For whom: the person deciding in Desktop.
- What an attacker gains: a way to ask the person again and again to turn the flag on for a site it names. The event writes nothing.
- Alternative: no request from the panel; the person finds the setting and types the frame's address.

## Where this differs from the patterns

- A closed list of chords, no clipboard, every form field painted and actions in the active tab only (a screenshot of a flagged tab is also taken in the background, point 3): Claude in Chrome 1.0.121 has none of these limits (read from its extension package on 2026-12-23; no public document). The reasons: the page gets every key as a trusted event, the classifier cannot judge what a chord does on a canvas, and the person is meant to see the work.
- The category `Change` in the relaxed mode and no lasting consent per site, because the target has no classification.
- The coordinate frame ends with the agent's own scroll, because a canvas that scrolls its content leaves the layout metrics unchanged (measured in Google Sheets on 2026-12-23).
- `\t` types Tab, so one call fills a row.
- The flag is per exact site and only in Desktop, not a global start option.

## Residual risks

- A redraw of the canvas between the consent and the click is not detectable by a hit test.
- A scale mistake, or a point from an old image, under a task consent clicks another cell without the person.
- A sheet with personal data or secrets, in a project without a PII policy, reaches the model as an image.
- A password widget drawn on the canvas, without a form element, is not painted.
- Text on the image, also text the person cannot see, reaches the model; no provider-side classifier covers Speedwave's tools[^3].
- A screenshot of a flagged tab that is not in front runs under focus emulation, so the page sees its visibility and focus change for the time of the capture and can tell that it was captured in the background. Whether the canvas of Excel Online or Google Sheets is current on such a capture is known only from the manual acceptance (M14); until then a stale image can show old cells to the model, and a point action on it is refused only when the view or the page changed.
- A screenshot of a flagged tab in the background is not visible to the person. Scenario: the person opens another, private sheet of the flagged site in the session tab and switches to another tab; a prompt-injected agent repeats screenshots and reads that sheet's cells, which `readPage` cannot read on a canvas, while nothing on screen changes. Before, the tab came to the front and the person saw it.
- During the capture the page counts as focused and active (`emulation_handler.cc` passes `is_activity=true`), so an API that requires focus, such as `navigator.clipboard.writeText`, may pass in the frame of that tab that last had the focus, for example an add-in frame in Excel Online. Scenario: repeated screenshots give such a frame repeated windows of at least 300 ms to write the person's clipboard while they work in another tab. Not verified whether Chromium's checks see the emulated focus; background actions without "Show what the agent does" had the same exposure before this change.
- Under P4, the text goes into a field that took the focus in the middle of typing, up to the next Enter or Tab.
- A document of a flagged origin embedded as a frame in another allowed tab is unpainted there too (inferred, not tested).
- Chrome behaviour the design relies on is partly known only from the Chromium sources: browser shortcuts not run by extension key events, the capture of a window covered by another window. A browser where `ExtensionDebuggerStrictPolicyRestrictions` is turned on again with `DisableScreenshots` or data loss prevention rules loses `chrome.debugger.attach()`[^10], so the extension stops working there altogether.
- The measurements cover one workbook, Chrome 159 and one Mac for Excel, and headless Chromium 160 on Linux for Google Sheets. Windows, the real Retina and Windows display scaling, and the chords in Excel are measured in the manual acceptance (`browser-extension/test/manual/screen-acceptance.md`).

## Consequences

- An Excel Online or Google Sheets task costs a screenshot before every click at a point, because a committed action ends the coordinate frame; the time to fill a sheet is measured in the manual acceptance.
- The extension's CDP allowlist and parameter checks grow for the flagged session only; an unflagged session keeps the stage 2 rules, and a frame a stage 2 extension could not take stays `BAD_FRAME`.
- The `clip` correction of decision point 3 also moves the mask of a screenshot without the flag to the right place at a tab zoom other than 100%.
- CI has no real Chromium for the extension; real Excel, Google Sheets, macOS and Windows are manual checks before merge.

## Alternatives rejected

- **Only the Name Box, the formula bar and Office Scripts.** Works only in Excel, takes 3.1 s for one `type` in the Name Box, and reads many cells through a script that can change the whole workbook and send its data out; Google Sheets stays out of reach.
- **A separate tool for coordinates.** The patterns keep one tool with two kinds of target[^1][^2], and a separate tool would double the descriptions the model reads.
- **A screenshot identifier in the arguments.** None of the patterns carries one; the coordinate frame of the last screenshot gives the same check.
- **The consent window in Desktop.** The person acts in Chrome, and the crop is taken in the extension.
- **Bringing a flagged tab to the front for a screenshot (`Page.bringToFront`).** It switches the person's active tab without a consent. Scenario: a prompt-injected agent repeats screenshots of a flagged tab while the person types in another tab; each one moves the flagged tab under the person's keystrokes, so the rest of their typing (a password, for example) lands in a cell of the flagged sheet and reaches the model with the next screenshot. Replaced by focus emulation on 2026-12-23 (decided by Kamil P after the review of the change).

## References

[^1]: Anthropic browser use tool, "Targets and coordinates": prefer references where the page has a usable accessibility tree; fall back to coordinates for canvas-rendered interfaces and elements inside cross-origin iframes: https://platform.claude.com/docs/en/agents-and-tools/tool-use/browser-use-tool

[^2]: OpenAI computer use, browser and desktop drivers: `BrowserToolset` methods act on a target from `read_page`, and `click_at`, `drag_path` and `hover_at` are off by default: https://developers.openai.com/api/docs/guides/tools-computer-use-sdk-drivers

[^3]: Anthropic, best practices for computer and browser use: the built-in prompt injection classifiers do not run on custom tool implementations: https://claude.com/blog/best-practices-for-computer-and-browser-use-with-claude

[^4]: Chrome DevTools Protocol, `Page.captureScreenshot`: https://chromedevtools.github.io/devtools-protocol/tot/Page/#method-captureScreenshot

[^5]: Anthropic computer use tool: earlier models accept up to 1,568 pixels on the long edge and about 1.15 megapixels in total: https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool

[^6]: Chrome DevTools Protocol, `Page.getLayoutMetrics` (`cssVisualViewport` with `clientWidth`, `clientHeight`, `scale` and `zoom`): https://chromedevtools.github.io/devtools-protocol/tot/Page/#method-getLayoutMetrics

[^7]: Chrome DevTools Protocol, `DOM.getNodeForLocation`: https://chromedevtools.github.io/devtools-protocol/tot/DOM/#method-getNodeForLocation

[^8]: Chrome DevTools Protocol, `Input.dispatchMouseEvent`: coordinates relative to the main frame's viewport in CSS pixels, `modifiers` with Shift=8: https://chromedevtools.github.io/devtools-protocol/tot/Input/#method-dispatchMouseEvent

[^9]: Chrome DevTools Protocol, `Input.dispatchKeyEvent`: `modifiers` (Alt=1, Ctrl=2, Meta/Command=4, Shift=8), `text`, `commands`: https://chromedevtools.github.io/devtools-protocol/tot/Input/#method-dispatchKeyEvent

[^10]: Chrome for Developers, debugger restrictions on managed browsers: `chrome.debugger.attach()` refused under `DisableScreenshots` or data loss prevention rules, turned off by default from Chrome 158, `ExtensionDebuggerStrictPolicyRestrictions`: https://developer.chrome.com/blog/debugger-enterprise-policy-restrictions

[^11]: Brave, "Unseeable prompt injections": an instruction drawn in faint text on an image was read from a screenshot and passed to the model as part of the user's request: https://brave.com/blog/unseeable-prompt-injections/

[^12]: Chrome DevTools Protocol, `Emulation.setFocusEmulationEnabled` (experimental): https://chromedevtools.github.io/devtools-protocol/tot/Emulation/#method-setFocusEmulationEnabled
