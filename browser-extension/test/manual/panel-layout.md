# Panel layout at the narrowest width (acceptance criterion 12)

Checks that the consent window's "Deny", the user step and "Pause agent" stay visible without scrolling at the narrowest side panel (320 px) with the prototype's extreme data. CI has no Chromium job for the extension, so this is a manual step before merge.

`panel-layout.html` loads the built `dist/dev/panel.js` and `panel.css` with a stub of the `chrome` API that serves one panel state. The state is chosen by the address fragment:

- `#type-500`: three typing requests of 500 characters into a field named by a 200-character word, a long subdomain, a 60-character project, a user step and a running action.
- `#word-200`: one typing request of a 200-character word.
- `#submit`: a submit with eight fields, some named by the 200-character word.
- `#delete`: a delete with a 500-character row and a 200-character page title.
- `#step`: a user step and a running action, no request.
- `#stopped`: a paused session.

## Steps

1. In `browser-extension/`, run `npm run build`, then `python3 -m http.server 8000` (a module script does not load from `file://`).
2. In Chrome, open `http://localhost:8000/test/manual/panel-layout.html#type-500`, open DevTools, turn on the device toolbar and set the size to 320 x 600.
3. In the DevTools console, run `layoutReport()`. Every present item must read `visible` and `horizontalScroll` must be `false`; `absent` is expected only for items the state does not have (no "Deny" in `#step` and `#stopped`, no step in `#stopped`).
4. Repeat step 3 for every state above, at 320 x 600, 320 x 480 and 320 x 400 (reload the page after changing the fragment).
5. Also open the real side panel of the dev build in Chrome, drag it to its narrowest width and check that the panel looks the same as the harness.

Record the date, the Chrome version and any `hidden` result in the issue.
