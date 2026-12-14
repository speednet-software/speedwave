# Speedwave browser extension

Chrome extension (Manifest V3) that lets the Speedwave agent read browser tabs the person adds to a session. It talks only to Speedwave Desktop, through the native messaging host `dev.speedwave.browser`. Stage 1 has two levels, chosen per project in Desktop. At the view level the agent can list the session's tabs, read the visible text of one of them and take a screenshot of the visible part of one, with form fields and embedded frames painted over. At the browse level it can also follow links on sites the project allows, open a link in a new tab, close the tabs it opened and scroll.

How it works:

- The person pairs the extension with Speedwave Desktop once: "Pair with Speedwave Desktop" in the side panel shows a six-digit code, the person types it into Desktop. The pairing key is a non-extractable WebCrypto key in IndexedDB.
- "Add this tab to <project>" in the side panel asks Desktop to open a session for the project Desktop last named in `project.active`; Desktop answers `NO_PROJECT` when its active project changed in the meantime. It puts the tab into the tab group "Speedwave: <project>" and attaches the debugger to it. Only tabs in that group are readable.
- `read_page` takes a `DOMSnapshot` of the tab and of each embedded frame's session (`Target.setAutoAttach`, iframes only, armed again at every read) and returns the rendered text nodes, without form field values, scripts, styles, attributes or nodes injected by other extensions. Headings start with `#`, list items with `- `, a link is `[text](#e<id>)` (`#f<k>e<id>` inside frame `k`, which cannot be followed); the link's address is not written. Only documents of the tab's own origin are read, at either level, and a frame of another origin only when the project's sites allow it, it has the first-use confirmation in this profile and the person did not decline it in this session; reading a frame never puts its site in the panel. Other frames, ad frames (`Page.getFrameTree`) and frames that could not be read are listed in `skipped_frames`. Secret-shaped strings (GitHub, GitLab, Slack and AWS tokens, `sk-` keys, JWTs, PEM private keys) are replaced with `[ukryto sekret]`. The text comes in parts of at most 48 000 characters; `cursor` is the offset of the next part.
- `screenshot` works only for the active tab of a window that is not minimised. It captures the visual viewport as PNG between two `DOMSnapshot`s, paints every `INPUT`, `TEXTAREA`, `SELECT`, `IFRAME`, `FRAME`, `OBJECT` and `EMBED` from both snapshots black on an `OffscreenCanvas` and sends a JPEG. When painting fails, nothing is sent (`REDACTION_FAILED`). Desktop decides whether a project may take screenshots.
- At the browse level Desktop sends the project's sites in `session.open` and again in `session.policy` whenever they change: a list of exact origins and `*.domain` wildcards, in list mode or in ask mode. `navigate` follows a link reference from the last `read_page` of the tab (the address is read from a fresh `DOMSnapshot` and does not leave the extension) or opens an address Desktop accepted. `openTab` opens a link in a new inactive tab of the session group; `closeTab` closes only tabs the agent opened; `scroll` sends one mouse wheel of 80 % of the viewport. There is no reload, back or forward.
- Every target of a navigation and every redirect is checked in the service worker: pages that are not on the web and the fixed denylist of the protocol (extension stores, password manager vaults, account and sign-in pages, the Google Workspace admin console) are refused; a host written with a trailing dot (`my.1password.com.`) counts as the host without it; the fixed denylist also applies to a tab the person adds, so "Add this tab" on such a page is refused and the panel says "This site cannot be added to a session.", also when the tab was to open a new session; an origin the person declined in this session is refused; an allowed origin needs a first-use confirmation in the panel once per browser profile; an origin outside the sites is refused in list mode and waits for the person's approval in the panel in ask mode. The panel does not open itself; the badge shows `?` while a site waits.
- Fetch is on only for the agent's own navigation: `Fetch.enable` for documents at the Request and Response stage just before `Page.navigate`, `Fetch.disable` after the main frame navigated or on any failure. Only requests of the tab's main frame are decided, locally within 2 s; a frame's document request continues untouched; a response with `content-disposition: attachment` is refused. Outside that window a navigation the person or the page starts is not paused; inside it a main-frame request is decided like the agent's own.
- A download that starts during a browse operation or within 2 s after it is cancelled when a session tab announced its URL or, without such an announcement, when its referrer is a session tab's site; the panel then says so. Downloads outside that window are not touched.
- Speedwave Desktop can also open a session itself ("Start session"); the panel then asks the person to add tabs to it.
- A tab leaves the session when it is closed, when it stays out of the session group for 500 ms (a group moved to another window keeps its tabs), when Desktop's `session.policy` drops the site the tab shows or was last confirmed on (a level change alone keeps it, and so does a tab the person added on a site that was never in the sites), or when it moves to another site (at the browse level: to a site the project does not allow; a move to an allowed site is reported to Desktop and the tab stays; when the site has no first-use confirmation in this profile yet, the tab stays held: `list_tabs` shows its last confirmed title and site, an operation that reads the page or follows a link answers `CONSENT_PENDING` and puts the site in the panel for approval, after a decline `CONSENT_DENIED`; `closeTab` and `navigate` to an address still work, a navigation the agent completes ends the hold, and after "Allow" in the panel the hold ends with the next operation on the tab or the next update of the tab). A tab opened from a session tab, such as a popup, is taken out of the group at once. Both kinds are listed in the panel as offered tabs; the agent cannot read them until the person adds them.
- "End" in the panel ends the session; it also ends when its last tab leaves, or when Desktop opened it for tabs that all could not be added.
- "Stop" in the panel, or Cancel on Chrome's debugging bar, stops the session: the debugger is detached from every tab, the tabs stay in the group, and the agent's calls fail until the person presses "Resume", which attaches the debugger again. A tab another extension blocks is paused; a tab that cannot be attached for another reason, or whose origin cannot be read, leaves the session.
- When another extension takes a tab from the debugger while the tab stays open (a password manager's menu in a login form does this), the tab is paused: the panel marks it "Paused by another extension", the agent's calls on it fail, and the extension tries to attach again after 1, 2, 4, 8, 16 and 30 s, then every 30 s, until it succeeds.
- The toolbar badge shows `!` for a stopped session, `?` for a site waiting for approval, `II` for a paused tab and `...` while the agent works; it is empty otherwise.

The protocol is defined in the speedwave repo (`crates/browser-protocol`); `protocol/` holds a pinned copy of its schema and test fixtures.

## Permissions

| Permission | Why |
|---|---|
| `debugger` | Reads the tabs in the session group through the DevTools Protocol. `src/sw/debugger.ts` allows six view methods (`Target.getTargetInfo`, `Target.setAutoAttach`, `DOMSnapshot.captureSnapshot`, `Page.getFrameTree`, `Page.getLayoutMetrics`, `Page.captureScreenshot`) and seven browse methods (`Page.enable`, `Page.navigate`, `Fetch.enable`, `Fetch.disable`, `Fetch.continueRequest`, `Fetch.failRequest`, `Input.dispatchMouseEvent`). A browse method is sent only for a session at the browse level, except the three that release a paused request or turn Fetch off; `Input.dispatchMouseEvent` is sent only with type `mouseWheel`. It handles five events (`Target.attachedToTarget`, `Target.detachedFromTarget`, `Fetch.requestPaused`, `Page.frameNavigated`, `Page.downloadWillBegin`); every other event is dropped before its parameters are read. Nothing from the `DOM`, `Accessibility` or `Runtime` domains. |
| `nativeMessaging` | The only channel to Speedwave Desktop, through the native host `dev.speedwave.browser`. |
| `storage` | `chrome.storage.local` keeps the pairing id, the install id and the origins the person confirmed for first use (at most 1000); `chrome.storage.session` keeps the connection status, the session with its tabs, sites and waiting consents, the agent navigation marks and the download window. |
| `tabGroups` | Names the session's tab group "Speedwave: <project>" and notices when the group is removed. |
| `sidePanel` | The extension's interface: connection status, pairing, "Add this tab", session tabs, sites waiting for approval. |
| `alarms` | Retries the connection to Desktop once a minute, every 5 minutes after 10 failed attempts; off while the native host is not installed. |
| `downloads` | `chrome.downloads.onDeterminingFilename` cancels downloads that the agent's browse operations start (see above). Requested from 0.1.0 because an update that adds a permission with an install warning disables the extension until the person accepts it. |

The manifest has no `tabs` permission, no host permissions, no content scripts and no web accessible resources; incognito is `not_allowed` and `externally_connectable` accepts no extension. `test/manifest.test.ts` pins all of this.

## Build and test

Node 24 is required. Dependencies are dev-only and installed without install scripts:

```sh
npm ci --ignore-scripts
npm run typecheck   # tsc on src/
npm test            # node --test on test/**/*.test.ts, with Node's type stripping
npm run build       # dist/store and dist/dev
npm run check       # all of the above, what CI runs
```

`build.mjs` bundles `src/sw/main.ts` and `src/panel/main.ts` with esbuild, without minification or source maps, and copies `public/`. Two variants come from the same code:

- `dist/store`: `public/manifest.json` copied verbatim, `channel` "store" in `ext.hello`.
- `dist/dev`: the same manifest plus the `key` field from `keys/dev-key.pub.b64`, `channel` "dev".

The static checks in `test/static.test.ts` and `test/build.test.ts` fail the build on network APIs, remote code, HTML sinks, `chrome.tabs.update`, `chrome.tabs.create` outside `openTab` (only for an inactive blank tab without an opener), `chrome.windows.create`, `chrome.scripting`, `chrome.debugger` outside `src/sw/debugger.ts`, any CDP method or event outside the allowlists, `pierce`, `DOM.*`, `getDocument`, `inputValue`, `textValue`, `Accessibility.*` and `Runtime.*`.

## Installing the dev build (Load unpacked)

Until the extension is in the Chrome Web Store, the team installs the dev build by hand. It works the same in Chrome, Edge and Brave.

1. Get the build: run `npm run build` and take `dist/dev`, or download [the dev build of the last successful pipeline on `main`](https://gitlab.speednet.pl/speedwave/browser-extension/-/jobs/artifacts/main/download?job=check), a zip that contains `dist/dev`.
2. Copy the contents of `dist/dev` into a folder of its own outside every Speedwave project directory, for example `~/Applications/speedwave-extension` on macOS or `%LOCALAPPDATA%\speedwave-extension` on Windows. A project directory is mounted into the agent's container read-write, so an extension loaded from there could be changed by the agent; `dist/dev` inside this checkout is replaced by every build.
3. Open the extensions page (`chrome://extensions`, `edge://extensions` or `brave://extensions`), turn on Developer mode, choose "Load unpacked" and select that folder.
4. In Speedwave Desktop, turn the browser integration on in a project. Desktop registers the native host `dev.speedwave.browser` for Chrome, Edge and Brave at once; no browser restart is needed. Then pair from the side panel. While the code is waiting, Desktop warns that the extension was loaded manually.

To update: replace the folder's contents with a newer `dist/dev` and press the reload button of the extension on the extensions page. The extension does not update by itself. The pairing survives a reload, because the extension id stays the same.

The extension id is `idfhaokoogcmdgjaippibfcflfaoafda` in every browser. It comes from the public key in `keys/dev-key.pub.b64`, which the build writes into the `key` field of the dev manifest (the first 32 hex characters of the SHA-256 of the key, mapped 0-f to a-p; `test/build.test.ts` checks it). Speedwave Desktop and its native host accept only this id. The repository holds only the public key, and an unpacked load needs nothing else. The private half of this key does not exist; a key whose private half is needed (a packed `.crx`, a store item with a fixed id) is generated anew, and its private half is kept in the team's 1Password vault, never in the repository.

Until Desktop has the browser integration on, the side panel reports that Speedwave Desktop is not installed for this browser. Turning the integration off in every project removes the registration and closes the connection.

## Updating the protocol pin

The extension never edits `protocol/`. To move the pin to a newer protocol commit, in a checkout of the speedwave repo next to this one:

```sh
SHA=$(git -C ../speedwave log -1 --format=%H -- crates/browser-protocol/schema crates/browser-protocol/fixtures)
for f in schema/browser-protocol-v1.schema.json fixtures/crypto-v1.json fixtures/frames-valid.json fixtures/frames-invalid.json fixtures/sites-v1.json; do
  git -C ../speedwave show "$SHA:crates/browser-protocol/$f" > "protocol/$f"
done
sha256sum protocol/schema/*.json protocol/fixtures/*.json
```

Then write `$SHA` into `commit` in `protocol/PIN.json`, replace the `sha256` values with the printed hashes, and run `npm run check`. `test/protocol-pin.test.ts` verifies the hashes and runs every fixture through the codec, the crypto code and the site matching (`fixtures/sites-v1.json` is also the source of the fixed denylist, imported at build time); a failure there means the extension has to follow the protocol change.
