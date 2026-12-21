# Panel layout at 320, 360 and 480 px

Checks that the consent window's "Deny", "Pause" and "End session" stay visible without scrolling at the narrowest side panel (320 px) with the prototype's extreme data, that the panel has no horizontal scroll at 320, 360 and 480 px, that tab titles are cut with an ellipsis while the remove button stays visible, and that the action history sits in the Activity section of the scrolling body, never in the dock. CI has no Chromium job for the extension, so this is a manual step before merge.

Decision of 2026-12-21 (RM-87510), replacing the one of 2026-12-19 that kept the last two entries above the dock buttons: the history keeps up to 50 entries per session in `chrome.storage.session`, each with its time and site; the panel lists them newest first in Activity, shows the latest 5 with "Show all N steps", adds a new step on top without redrawing the list and highlights it for about 1.5 s (no highlight under `prefers-reduced-motion`). Only the "Now" row is a live region. The dock holds the state label, "Pause" or "Resume" and "End session", which asks inline before it ends the session. The history no longer collapses while a consent window waits, because it is not in the dock.

`panel-layout.html` loads the built `dist/dev/panel.js` and `panel.css` with a stub of the `chrome` API that serves one panel state. The state is chosen by the address fragment:

- `#type-500`: three typing requests of 500 characters into a field named by a 200-character word, a long subdomain, a 60-character project, a user step and a running action.
- `#word-200`: one typing request of a 200-character word.
- `#submit`: a submit with eight fields, some named by the 200-character word.
- `#delete`: a delete with a 500-character row and a 200-character page title.
- `#step`: a user step and a running action, no request.
- `#stopped`: a paused session.
- `#history`: a user step, a running action and 13 history entries, two of them of 200 characters, no consent window.
- `#working`: a running action and the same 13 entries, nothing waiting.
- `#idle`, `#unpaired`, `#code`: no session; connected, not paired, and the pairing code.

Every session state carries the same 13 history entries and two tabs, one titled by the 200-character word.

## Steps

1. In `browser-extension/`, run `npm run build`, then `python3 -m http.server 8000` (a module script does not load from `file://`).
2. In Chrome, open `http://localhost:8000/test/manual/panel-layout.html#type-500`, open DevTools, turn on the device toolbar and set the size to 320 x 600.
3. In the DevTools console, run `layoutReport()`. Every present item must read `visible`, `horizontalScroll` must be `false`, `historyInDock` must be `0`, `titlesCut` and `removeButtonsInside` must be `true`; `absent` is expected only for items the state does not have (no "Deny" in `#step`, `#stopped`, `#history` and `#working`, no dock buttons in `#idle`, `#unpaired` and `#code`).
4. Repeat step 3 for every state above, at 320 x 600, 320 x 480 and 320 x 400, then at 360 x 600 and 480 x 600 (reload the page after changing the fragment).
5. Check `historyRows`: `5` in every session state. In `#history`, click "Show all 13 steps": 13 rows, each with its time and site, the 200-character entries cut after two lines, and hovering a row shows its whole text; "Show the latest 5" folds the list back. "Hide" in the Activity header hides the list and "Show" brings it back.
6. In `#working`, click "End session": the dock shows "End the session? The agent loses access to these tabs. The tabs stay open and leave the Speedwave group." with "End session" and "Cancel", and focus is on "Cancel". "Cancel" brings the dock back.
7. Check `fonts` in the report: `Inter 400`, `Inter 500`, `Inter 600` and `JetBrains Mono 400` or `500` are listed, and the Network panel shows the `.woff2` files loaded from `localhost:8000/dist/dev/fonts/`, no other host. Switch the system appearance (or DevTools, Rendering, `prefers-color-scheme: light`): the panel turns light with readable text.
8. In DevTools, Rendering, emulate `prefers-reduced-motion: reduce`, and check in the real side panel (step 9) that a new step appears without the green fade.
9. Also open the real side panel of the dev build in Chrome, drag it to its narrowest width and check that the panel looks the same as the harness. While the agent works, scroll the Activity list down: new steps appear at the top, the rows you look at do not move, and nothing flickers.

Record the date, the Chrome version and any `hidden` result in the issue.
