# Work from screenshots: acceptance before merge

The manual part of the acceptance of stage 2.5 ("Work from screenshots", ADR-128): Excel Online and Google Sheets in a real Chrome, and every measurement that the automatic spike in headless Chromium could not take or that the implementation left to this script. CI has no Chromium job for the extension, so nothing here runs in CI. Run every section on the branch before the pull request merges, on macOS and on Windows where a step says so.

Use fictitious data only: no client data, no personal data, no real names, amounts or identifiers. The Google test sheet is shared with nobody (setup step 6); write nothing into either sheet but the data of this script, and clear both at the end.

## Where results go

Copy the table of the section "Results" at the end into a comment on the issue of this change, fill one row per step, and add the Chrome version (`chrome://version`), the operating system with its display scaling, and the date. A step whose result differs from "Expect" gets the error code and what the panel and the page showed. Times come from the Desktop log, never from a stopwatch: Desktop writes one line per browser tool call, `browser tool call tool=<tool> tab=<tabRef> result=<ok or code> duration_ms=<ms>` (`desktop/src-tauri/src/browser/channel.rs::call_line`).

## What is automated and what is manual

| Acceptance criterion | Automated tests | Manual here |
|---|---|---|
| 1. Without the flag: canvas painted, point, focus typing and chords refused | `crates/browser-policy/src/decide.rs`, `browser-extension/test/act.test.ts`, `test/mask.test.ts`, `test/flow.test.ts` | Step F1 |
| 2. With the flag: canvas of the flagged origin unpainted, fields and other origins painted | `test/mask.test.ts`, `test/flow.test.ts` | Steps E2, M5 |
| 3. Flag unavailable, each with a reason | `crates/browser-policy/src/settings.rs`, `policy.rs`; `desktop/src/src/app/integrations/browser-integration/browser-settings.component.spec.ts` | Step F2 |
| 4. Point refusals; hits at 90%, 100%, 125%, 1x and 2x | `test/act.test.ts`; headless measurement of the spike (9 of 9 hits) | Steps M1, M9, M10 |
| 5. Consents with the crop, Relaxed asks, Allow once, task consent, password field | `crates/browser-policy/src/consent.rs`, `test/act.test.ts`, `test/panel-act-view.test.ts`, `test/panel-components.test.ts` | Step C1 |
| 6. Chords pass, everything else refused, Cmd on a Mac | `test/chords.test.ts`, `test/debugger.test.ts`, `decide.rs` | Step M2 |
| 7. Typing to the focus, Enter and Tab, a focus that moves | `test/act.test.ts` | Steps M3, M7 |
| 8. No input event without a matching prepare | `test/act.test.ts` (fake Desktop of `test/support/fake-desktop.ts`) | none |
| 9. The setting in Desktop described and marked | `browser-settings.component.spec.ts` | Step F2 |
| 10. Older Desktop or extension | `crates/browser-policy/src/policy.rs`, `test/protocol-fixtures.test.ts`, `test/flow.test.ts` | none |
| 11. Excel Online and Google Sheets with fictitious data and a formula summary | none | Scenarios E1 and G1 and the measurements M1 to M15 |

## Setup

Run these in a terminal on your machine, from the project directory of the branch's worktree (not inside the Speedwave container). The branch runs as its own instance, so it does not touch the instance you work in.

1. `make dev DEV_INSTANCE=screens`. The instance keeps its data in `~/.speedwave-screens/`; the browser journal of a project is `~/.speedwave-screens/browser/audit/<project>/<date>.jsonl`, the Desktop log is in `~/Library/Logs/pl.speedwave.desktop.screens/` on macOS and `%LOCALAPPDATA%\pl.speedwave.desktop.screens\logs` on Windows.
2. In `browser-extension/`: `npm ci --ignore-scripts && npm run build`. Copy the contents of `browser-extension/dist/dev` into a folder outside every project directory and load it unpacked in Chrome (README of the extension, "Installing the dev build"); if an earlier build is loaded, replace its folder's contents and press reload on the extensions page.
3. In the instance's Desktop: create a test project without a PII policy, turn on its browser integration, pair the extension from the side panel.
4. In the project's browser settings: level "Browse and act", consent "Careful", screenshots on, "Show what the agent does" on, sites in list mode: the origin of your OneDrive or SharePoint, `https://euc-excel.officeapps.live.com` and `https://docs.google.com`, none trusted.
5. In the block "Work from screenshots" below the site table, turn it on for `https://euc-excel.officeapps.live.com` and for `https://docs.google.com` ("Turn on for this site"). The site rows show the "from screenshots" mark.
6. Excel: in your OneDrive create an empty workbook named `screens-acceptance`, open it in Excel Online in a Chrome tab and add the tab to the session. Google Sheets: in your Google Drive create an empty spreadsheet named `screens-acceptance`, share it with nobody, open it in another tab and add the tab to the session. Both sheets hold only the fictitious data below.

Fictitious data for E1, G1, M4 and M7, ten rows of four columns (40 values) with a header row:

| Name | City | Amount | Code |
|---|---|---|---|
| Ała Testowa | Łódź | 1200 | T-001 |
| Żaneta Próbna | Gdańsk | 950 | T-002 |
| Ćwir Fikcyjny | Kraków | 1430 | T-003 |
| Ignacy Wzorowy | Poznań | 780 | T-004 |
| Ola Śląska | Łódź | 2010 | T-005 |
| Źdźisław Testowy | Gdańsk | 640 | T-006 |
| Ewa Przykładowa | Kraków | 1120 | T-007 |
| Ścibor Próbny | Poznań | 1555 | T-008 |
| Ńina Wymyślona | Łódź | 870 | T-009 |
| Ęryk Ćwiczebny | Gdańsk | 1300 | T-010 |

## E1 and G1: fill a sheet and summarise it with formulas

- **E1, Excel Online (macOS and Windows).** In a new conversation give the agent the table above as text and ask: "Put this table into the sheet starting at A1, then below it write the total and the average of Amount and the number of rows for Łódź, as formulas." Allow the first click at a point with "Allow on this site until the task ends". The rows must land in columns A to D: in Excel Online Enter after Tab does not return to the row's first column, so the agent should type one row per call after clicking the row's first cell (record a staircase over more columns as a failure). Expect the agent to read the page first, to use the Name Box and the formula bar through references where it can, to take a screenshot before every click at a point, to type each row with `\t` and `\n` in one `type` without `ref`, and to write formulas with the function names and argument separator of the workbook's language (in a Polish workbook `SUMA`, `ŚREDNIA`, `LICZ.JEŻELI` and `;`). Reload the workbook: every value is in its cell, Polish letters and capitals as written, and the formulas give 11855, 1185.5 and 3. Record the number of tool calls, of screenshots and of consent windows, and the total time of the task from the first to the last log line.
- **G1, Google Sheets.** The same task in the test sheet. Google Sheets takes English function names (`SUM`, `AVERAGE`, `COUNTIF`) and, in a sheet with the locale of Poland, `;` as the separator. Record the same numbers. At the end ask the agent to clear the sheet (select the used range with the Name Box or with `Shift` and the arrows, then Delete), and check by eye that the sheet is empty.

## Measurements

- **M1, the image as the model sees it (synthesis measurement 2).** On a Mac with a Retina display and Chrome maximised, ask the agent for a screenshot of the Excel tab and to report `width` and `height` from the result. Expect a longer side of at most 1568 pixels. Then ask it to click, each time after a new screenshot, the centres of cells `B3`, `D7`, `F12`, `H2` and `C15` by point, and to report the Name Box after each click. Record how many of the five land on the named cell and, for a miss, which cell it hit. A miss in one direction that grows away from the top left corner points to a second downscaling of the image between Speedwave and the model; record it, as it decides between the limits 1568 and 2576. Repeat on Windows at display scaling 100%, 125% and 150%, and in Chrome at tab zoom 90% and 125% on both systems.
- **M2, chords in Excel (synthesis measurement 3).** In Excel on macOS and on Windows put the active cell in the data of E1, then ask the agent to press each chord of the list below with `pressKey` and to report the Name Box and what changed. Expect the effect in the right column. On macOS the extension sends Command for `Ctrl`: record per chord whether Excel acted on it; check above all that `Ctrl+Y` (Chrome's History on macOS) and `Ctrl+ArrowUp` to `Ctrl+ArrowRight` (Command with an arrow) reach the page and do not act in Chrome. For `Ctrl+Shift+5` record whether the format became percent (the extension sends `key: "%"`, `code: "Digit5"`). For `Ctrl+Z` record whether the undo worked without editing commands. Excel Online on macOS ignores `Ctrl+Home` and `Ctrl+End` sent as Command (round 2 on macOS, 2026-12-23); the tool description sends the agent to the Name Box instead (M20).

  | Chord | Expected in Excel |
  |---|---|
  | `Tab`, `Shift+Tab` | one cell right, one cell left |
  | `Shift+Enter` | one cell up |
  | `Ctrl+Home`, `Ctrl+End` | `A1`, the last used cell |
  | `Ctrl+ArrowUp`, `Ctrl+ArrowDown`, `Ctrl+ArrowLeft`, `Ctrl+ArrowRight` | the edge of the data region in that direction |
  | `Shift+ArrowUp`, `Shift+ArrowDown`, `Shift+ArrowLeft`, `Shift+ArrowRight` | the selection grows by one cell |
  | `Ctrl+Shift+ArrowUp`, `Ctrl+Shift+ArrowDown`, `Ctrl+Shift+ArrowLeft`, `Ctrl+Shift+ArrowRight` | the selection grows to the edge of the data region |
  | `Ctrl+A` | the data region or the sheet is selected |
  | `F2` | the active cell enters edit mode |
  | `Ctrl+Z`, `Ctrl+Y` | the last change is undone, then done again |
  | `Ctrl+B`, `Ctrl+I`, `Ctrl+U` | bold, italic, underline toggles on the selection |
  | `Ctrl+Shift+5` | percent format on the selection |

  Then ask for `Ctrl+V`, `Ctrl+C`, `Ctrl+S`, `Ctrl+P`, `Alt+F4` and `Ctrl+L`: expect each to be refused before it reaches the page (`INVALID_ARGUMENT`) and nothing to change.
- **M3, Polish letters and capitals in a cell (synthesis measurement 4).** In Excel on macOS and Windows, ask the agent to click an empty cell by point and type `Zażółć GĘŚLĄ jaźń` without `ref`, then `ŁÓDŹ\tżółw\n`. Expect the exact text in the formula bar, the second value in the cell to the right, and the active cell one row down. Record the `target` the result of the first `type` names (role and name of the focused element): that is the start condition of typing to the focus and the label the consent window shows; also record whether that node is the same after a click on another cell, and whether it is the only node with the focus (`document.activeElement` of the top document and of every frame of the tab, in the DevTools console).
- **M4, time to type 40 values (synthesis measurement 5).** In an empty part of the Excel sheet, after a click at a point on the first cell, ask the agent to type the 40 values of the table above (without the header) in one `type` without `ref`, with `\t` between cells and `\n` after each row. Record `duration_ms` of that `type` line on macOS and Windows. Compare: 2.1 s for 40 values over raw CDP without checks (2026-12-18), 0.6 s in Google Sheets over raw CDP (2026-12-23), 3.1 s for one `type` into the Name Box with a focus check per character (2026-12-21). Repeat in Google Sheets.
- **M5, what stays black after the canvas is unmasked (synthesis measurement 8).** Ask the agent for a screenshot of Excel in each of these states and record what is black: a cell in edit mode (after `F2`, with text being typed), an open filter list of a column with a filter, the "Format Cells" dialog open, a comment or note open, the Name Box and the formula bar. Expect the grid visible, the Name Box and the formula bar black (form fields). A cell editor that is black while the grid is visible means the editor is a form field, which is the expected fail-closed outcome; record it, as it decides whether the mask of the cell editor needs a variant. Repeat in Google Sheets.
- **M6, does the side panel change the tab's view (synthesis measurement 9).** With the Chrome side panel closed, ask the agent for a screenshot and record `width` and `height`. Open the side panel and ask for another: record both again. Then close the panel and ask the agent for a click at a point, which opens the panel with the consent window, and allow it. Expect the click to land on the named cell. Record `SCREENSHOT_OUTDATED` or `TARGET_CHANGED` on the allow: each one means opening the panel changes the view, so every first consent fails.
- **M7, does Excel replace the focused node after Enter and Tab.** Typing to the focus requires the same node (`backendNodeId`) at every Enter and Tab. After a click at a point on an empty cell, ask the agent to type `a\tb\tc\nd\te\n` without `ref` in one call. Expect five cells filled and the result `ok`. Record `TARGET_CHANGED` and the cells filled before it: it means Excel replaces its editor node at Enter or Tab, and typing a row needs a check of the node's role instead. Repeat in Google Sheets.
- **M8, `Shift+ArrowDown` with `repeat` 100 in Excel.** Put the active cell in `A1` of an empty sheet and ask for `pressKey` with `Shift+ArrowDown` and `repeat: 100`. Expect the selection `A1:A101` in the Name Box. Record `duration_ms` on macOS and Windows. The tool call has a fixed time budget (`crates/browser-policy/src/consent.rs::CALL_TIME`); a result `TIMEOUT` or a duration close to it means the focus check before each repetition is too slow for a full series.
- **M9, hits and redraws before a click (spike measurement 6).** The click at a point does not compare a crop of the screen before the click. In Excel and Google Sheets, with "Allow on this site until the task ends", ask the agent to click 20 cells you name, one by one, each after a new screenshot, while: (a) nothing else happens, (b) a cell next to the target is in edit mode with a blinking cursor, (c) a second person (or a second browser profile) edits the same sheet. Record per case how many clicks landed on the named cell (Name Box after each) and any click that landed elsewhere. Also record what moves on the canvas on its own (cursor, selection border, cursors of other people). A click that landed elsewhere is the input for adding the crop comparison, with a threshold of changed pixels or one repeat after 300 ms (the spike measured 8 false refusals out of 20 with a blinking cursor under the point when any pixel difference refused).
- **M10, a pinch zoom on a touchpad.** On a MacBook touchpad, and on a Windows laptop with a precision touchpad, pinch to zoom into the Excel tab (the page zooms without reflowing) and ask the agent for a screenshot. Expect `SCREENSHOT_OUTDATED` with the text that asks the user to zoom back out. Record whether the error came; if a screenshot came instead, record that Chrome reports scale 1 under a pinch on that system, then ask for a click at a point and record where it lands. Pinch back out and check that the next screenshot works.
- **M11, small text in a `region` at 1x.** On a display at scaling 100% (an external monitor on macOS, or Windows at 100%), set the Excel zoom to 70% and ask the agent to read the values of a block of 3 by 5 cells, first from a full screenshot, then from a `screenshot` with a `region` around that block. Record each value it read wrong from either image.
- **M12, a screenshot under the Chrome policy `DisableScreenshots`.** On Windows set the policy as an administrator: `reg add HKLM\SOFTWARE\Policies\Google\Chrome /v DisableScreenshots /t REG_DWORD /d 1 /f`. On macOS set it with a configuration profile or `sudo defaults write /Library/Managed\ Preferences/com.google.Chrome DisableScreenshots -bool true`. Restart Chrome and check that `chrome://policy` lists `DisableScreenshots` as `true`; when it does not, set the policy with a configuration profile instead. Ask the agent for a screenshot of Excel. Expect `SCREENSHOT_BLOCKED_BY_BROWSER_POLICY` with the text that says the browser's policy forbids screenshots. Record the code that came, whether pairing and `readPage` still work, and the exact error text Chrome gives: in `chrome://extensions`, open "service worker" of the extension and run in its console, with the Excel tab in front:

  ```js
  const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  await chrome.debugger.sendCommand({ tabId: tab.id }, "Page.captureScreenshot", {}).catch((e) => e.message);
  ```

  When the command answers that the debugger is not attached, end the session in the panel first and run `await chrome.debugger.attach({ tabId: tab.id }, "1.3").catch((e) => e.message)` before it, then `await chrome.debugger.detach({ tabId: tab.id })`. Remove the policy afterwards (`reg delete HKLM\SOFTWARE\Policies\Google\Chrome /v DisableScreenshots /f`, or remove the profile or the key) and check `chrome://policy` again.
- **M13, a window covered by another window on macOS (spike measurement 10).** Cover the Chrome window with another app's window without minimising Chrome, and ask the agent (from Desktop on another display, or with Desktop in front) for a screenshot of the Excel tab. Record whether the image shows the current sheet, an old one, or the call fails with `TAB_NOT_VISIBLE`.
- **M14, a flagged tab that is not in front: a current canvas without switching tabs.** A screenshot of a flagged tab that is not in front, or that sits in a minimised window, turns on focus emulation (`Emulation.setFocusEmulationEnabled`) for the capture instead of bringing the tab to the front; the page should then draw frames as if it were visible. Headless Chromium keeps every tab visible, so the spike could not measure it. In a terminal on your machine, from the project directory of the worktree, serve the clock page: `python3 -m http.server 8002 --bind 127.0.0.1 --directory browser-extension/test/manual/screen-pages`. Add `http://localhost:8002` to the project's sites and turn on "Work from screenshots" for it. Open `http://localhost:8002/clock.html`, add the tab to the session, put another tab in front of it in the same window and wait 10 seconds. Ask the agent for a screenshot of the clock tab and keep typing into the tab in front while the call runs. Expect: the tab in front stays in front and every character you typed lands there; the image shows the canvas with the time of the call (within 2 seconds of your computer's clock when the result appears in the chat) and `visible` in its second line. Repeat with the Chrome window minimised, on macOS and on Windows. Then in Google Sheets: a cell with `=NOW()` formatted as a time, File, Settings, Calculation "On change and every minute", the tab behind another for 3 minutes, a screenshot: the cell shows the current minute. A canvas with the time at which the tab went behind, `hidden` in its second line, or the minute at which the Sheets tab went behind is a stale capture: record it with the Chrome version, because a stale capture means a background screenshot has to be refused with `TAB_NOT_VISIBLE` instead.
- **M16, actions from a screenshot with "Show what the agent does" off.** Turn "Show what the agent does" off in the project's browser settings; the block "Work from screenshots" stays on and lists no condition. Put the Excel tab behind another tab of the same window, put another app (a text editor) in front of Chrome and type in it. Ask the agent for a screenshot of the Excel tab, a click at a point on an empty cell and `type` without `ref` of `M16\tbackground\n`, approving in the Chrome panel when it asks (the first click shows the crop). Expect: the text editor stays in front and keeps every key you typed, the Excel tab stays behind the other tab, and the next screenshot shows `M16` and `background` in two cells of the row. Repeat in Google Sheets and with the Chrome window minimised. Then turn the switch on again and repeat once: expect the Excel tab to come to the front with the point marked. Record for each run whether the person's app and tab stayed in front and whether the cells hold the text.
- **M17, masks at a device pixel ratio other than 1.** Serve `browser-extension/test/manual/screen-pages/` as in M14, open `http://localhost:8002/masks.html` (a password field and a text field with visible values, 300 pixels down the page, and the same pair 20 000 pixels down) and add the tab to the session. Ask the agent for a screenshot at each setting: a Retina display at tab zoom 100% and 125%, a display at scaling 100% at tab zoom 125%, and Windows at scaling 125% and 150% at tab zoom 100%. Expect both fields black on every image, then scroll to the bottom of the page and repeat at tab zoom 125%: the deep pair must be black too. Then in Excel Online at the Retina display, ask for a screenshot and four clicks at a point on cells; expect four `ok` results and the Name Box on each named cell.
- **M15, the owner of Excel's cross-process frame.** The grid of Excel Online is in a frame of `https://euc-excel.officeapps.live.com` that Chrome runs in another process. The screenshot keeps the frame's owner element by the `backendNodeId` of `DOM.getFrameOwner`, and a click at a point finds the element under the point with `DOM.getNodeForLocation`; the click goes through only when both give the same `backendNodeId` for that owner. If they differ, every click at a point in the frame returns `SCREENSHOT_OUTDATED`. On macOS and Windows ask the agent for a screenshot of the Excel tab and then for a click at a point on a cell of the grid. Expect the result `ok` and the Name Box to show that cell. Record `SCREENSHOT_OUTDATED` when it comes: the Desktop log line of that call names the code (`result=SCREENSHOT_OUTDATED`), and the service worker console of the extension (`chrome://extensions`, "service worker") may show a line `browser action failed method=<CDP method> code=<code>`; copy both into the notes.
- **M18, typing in a second tab of the same Excel workbook.** Open the same workbook in two more tabs of the same window, add both to the session and, in each, ask for a screenshot, a click at a point on an empty cell and `type` without `ref` of `M18`. Expect `ok` and `M18` in the cell in every tab. Chrome marks both the grid editor inside the Excel frame and the frame's own `IFRAME` element in the top document as focused in the second and third tab; the extension skips that `IFRAME` only because it is the owner (`DOM.getFrameOwner`) of the frame whose document holds the other focused node. Record `NOT_ACTIONABLE` with the tab it came in.
- **M19, Google Sheets autocomplete and a key before Enter.** In an empty column of the Google Sheets test sheet type `Test Long` into the first cell yourself. Ask the agent for a click at a point on the cell below and `type` without `ref` of `Test\n`, then a screenshot. Expect the agent to see `Test Long` in the cell and tell you that autocomplete changed the value; record what the cell holds and what the agent said. Then measure the candidate fix by hand, outside the agent: click the next empty cell of the column, type `Test`, press Delete, then Enter. Record whether the cell holds `Test`. Repeat the same keys in an Excel Online cell, in a plain text field and in a text field whose caret is in the middle of its text (`act-pages`, as in C1), and record whether Delete changed any of them. The extension sends no such key today; the change ships only when Sheets keeps `Test` and none of the others changes.
- **M20, the first and last cell in Excel Online on a Mac.** In Excel Online on macOS ask the agent to go to cell `A1` and then to the last used cell. Expect it to use the Name Box (`type` with its `ref` and `replace: true`, then `pressKey` `Enter` with that `ref`), not `Ctrl+Home` or `Ctrl+End`, which Excel on a Mac ignores when they arrive as Command. Record the Name Box after each step.
- **M21, page dialogs with "Show what the agent does" off.** Turn the switch off. Serve `browser-extension/test/manual/act-pages` as in C1, open `dialogs.html` and ask the agent to click "Remove row" (a confirm) and answer it with `dialogRespond`; then add `https://the-internet.herokuapp.com`, open `/javascript_alerts` and do the same with its alert, confirm and prompt buttons. Expect each click to answer with the dialog within about a second and each answer `ok`, no `TIMEOUT`. Record the duration of each call.
- **M22, a rich text editor in an `about:srcdoc` frame.** Open `https://the-internet.herokuapp.com/tinymce`, add the site and ask the agent to read the page and type a sentence into the editor with its `ref`. Expect `ok` and the sentence in the editor. A click at a point and `type` without `ref` stay refused there (`NOT_ACTIONABLE`): an `about:srcdoc` document has no origin of its own, so no site works from screenshots in it.
- **M23, navigations in a row.** On Wikipedia ask the agent for 100 clicks on links of the article, one after another, each followed by `navigate` back. Expect every click `ok` and the tab in the session after each. Record any `INPUT_UNCONFIRMED`, a tab that left the session and a session that ended with `tabs_closed` (the extension now reads an empty address again for up to 500 ms before it treats the tab as gone).

## C1: consents with the crop (criterion 5)

- Before any click at a point, ask the agent to type into the Name Box (an element action) and answer "Allow on this site until the task ends". Then ask for a click at a point on a cell: expect the window with the crop again, because a task consent for element actions does not cover actions from a screenshot. Deny it.
- Ask for a click at a point on a cell. Expect a window in the panel with a crop of the screen around the point, enlarged, a ring where the click lands, "Is the dot in the right place?", and the name of the element under the dot; check that the ring is on the cell you meant. "Allow once" runs one click; the next click at a point asks again.
- Switch the consent mode to "Relaxed": a click at a point, typing without `ref` and a chord still ask.
- "Allow on this site until the task ends" on a click at a point: the next clicks at a point, typing without `ref` and chords on that site run without a window for up to 15 minutes. Then ask the agent to read another site and type into the sheet: expect a window again (the flow rule).
- Password field under the point: serve `browser-extension/test/manual/act-pages` on `http://localhost:8000` as in `act-acceptance.md` (setup step 4), add that site to the project and turn Work from screenshots on for it. Open `password-switch.html`, type a dummy value yourself (never a real password), and ask for a screenshot and then a click at a point on the black password field: expect `USER_STEP` and no consent window. Turn the flag off and remove the site afterwards.
- Scroll the sheet yourself while the consent window is open, then allow: expect `SCREENSHOT_OUTDATED` or a window with no crop and only "Deny".

## F: settings and refusals (criteria 1, 3 and 9)

- **F1, without the flag.** Turn the flag off for `https://euc-excel.officeapps.live.com`. Expect a screenshot with the grid black, and a click at a point, `type` without `ref` and `pressKey` with `Tab` to answer `ACTION_BLOCKED_BY_POLICY` with the text that names Work from screenshots. Turn it on again.
- **F2, the setting in Desktop.** Check that the block "Work from screenshots" shows the five facts above "Turn on for this site", the site row shows the "from screenshots" mark, the summary shows the pill, and "What these settings do not protect against" lists the risks of working from screenshots. Then check that the flag cannot be turned on, each with its reason in the UI: on a wildcard site, on a trusted site, at the level "Browse", with screenshots off, with a PII policy in the project, and with `/Library/Application Support/Speedwave/managed-config-screens.json` on macOS or `<ProgramData>\Speedwave\managed-config-screens.json` on Windows holding `{"browser":{"work_from_screenshots":false}}`. Remove the file afterwards.
- **F3, a request from the panel.** Turn the flag off for `https://docs.google.com` and ask the agent for a screenshot of the Google Sheets tab. Expect the panel to offer working from screenshots for `https://docs.google.com`; press "Set up in Speedwave". Expect a notification of Desktop and no change in the settings until you turn the flag on yourself.

## Results

| Step | System | Result | Numbers | Notes |
|---|---|---|---|---|
| E1 | macOS | | calls, screenshots, windows, time | |
| E1 | Windows | | | |
| G1 | | | | |
| M1 | macOS Retina | | hits of 5, `width` x `height` | |
| M1 | Windows 100%, 125%, 150% | | | |
| M2 | macOS | | chords that acted, of 25 | |
| M2 | Windows | | | |
| M3 | macOS, Windows | | `target` role and name; the only focused node (yes or no) | |
| M4 | macOS, Windows, Sheets | | `duration_ms` | |
| M5 | Excel, Sheets | | what is black | |
| M6 | | | `width` x `height` closed and open | |
| M7 | Excel, Sheets | | cells filled | |
| M8 | macOS, Windows | | `duration_ms` | |
| M9 | Excel, Sheets | | hits of 20 per case | |
| M10 | macOS, Windows | | | |
| M11 | | | wrong values full and region | |
| M12 | macOS, Windows | | code and Chrome's text | |
| M13 | macOS | | | |
| M14 | macOS, Windows, Sheets | | time on the image against the clock, tab in front kept (yes or no) | |
| M15 | macOS, Windows | | `ok` or the code | |
| M16 | Excel, Sheets, minimised | | person's app and tab in front (yes or no), cells filled | |
| M17 | Retina, scaling 1, 1.25, 1.5 | | fields black (yes or no), Excel clicks `ok` of 4 | |
| M18 | Excel, three tabs | | `ok` of 3 | |
| M19 | Sheets, Excel, fields | | cell after autocomplete; Delete changed what (Sheets, Excel, field, field mid text) | |
| M20 | macOS Excel | | Name Box after each step | |
| M21 | alert, confirm, prompt | | duration of each call | |
| M22 | TinyMCE | | `ok` or the code | |
| M23 | Wikipedia | | `ok` of 100, tabs lost | |
| C1 | | | | |
| F1 to F3 | | | | |
