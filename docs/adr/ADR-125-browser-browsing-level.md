# ADR-125: Browser browsing level (P2)

> **Status:** Proposed
> **Date:** 2026-12-11
> **Context:** RM-87102 (Epic RM-86955). Up to RM-87103 the agent only reads the tabs the person adds (level `view`, [ADR-124](ADR-124-page-reading-and-data-protection.md)). The browsing level lets the agent follow links on sites the person allows for a project, in the tabs of the project's session. This ADR records where each side enforces the site policy, where page addresses may come from, how the person approves sites, and how Fetch and downloads are limited to the agent's own operations.

## Context

- A page the agent opens is a request under the person's own browser profile, with their cookies. A GET can change state on the site: mark a message as read, record a visit, use up a one-time link. An address the model builds can carry data from the conversation to any server that receives it.
- Desktop decides every tool call but cannot see a redirect, the target of a link or a human navigation in time to stop it; the extension can, through the Chrome DevTools Protocol `Fetch` domain, which pauses a request until the extension continues or fails it[^1].
- A wildcard such as `*.github.io` or `*.co.uk` covers sites of many unrelated owners. The Public Suffix List names the suffixes under which anyone can register a name[^2].
- Chrome reports a download a page starts through `Page.downloadWillBegin`[^3], and an extension can cancel a download before it is written through `chrome.downloads.onDeterminingFilename`[^4].

## Decision

1. **Level `browse` and four tools.** `Level::Browse` joins `Level::View` (`crates/browser-protocol/src/codes.rs`). The tools `navigate`, `openTab`, `closeTab` and `scroll` (`crates/browser-policy/src/catalogue.rs`) need it; a project at `view` gets `BROWSE_DISABLED` and a read-only project `READ_ONLY` before anything is sent (`decide.rs::decide`). Their MCP annotations follow the R10 table of RM-86955: `scroll` is not read-only and not destructive, `navigate` and `openTab` are destructive, `closeTab` is destructive and idempotent, all have `openWorldHint`[^5]. The hub's read-only gate ([ADR-108](ADR-108-access-policy-in-the-hub-and-read-only-mode.md)) refuses all four, because none is `readOnlyHint`. There is no reload, back or forward.
2. **Address provenance.** A page is reached by a link of the last `readPage` of that tab (`linkRef`, the `e<n>` reference of a link in the tab's main document, document 0 of its snapshot; a link inside a frame has an `f<k>e<n>` reference, which Desktop refuses with `INVALID_ARGUMENT`). `navigate({tabRef, url})` accepts an address only when it is the start address of an exact site on the project's list (the origin with an empty path or `/`, no query, fragment or user info) or when the exact site has the flag "the agent may build addresses" (`build_urls`, off by default, set in Desktop). Every other address, also in ask mode, is `URL_NOT_FROM_PAGE` (`policy.rs::ProjectPolicy::url_target`). The flag is accepted only on an exact site, never on a wildcard (`settings.rs::check_rule`). The model never sees the address behind a link: the extension resolves the reference itself.
3. **The site policy and who enforces it.** A project's settings (`integrations.browser` of its entry in the person's `config.json`, RM-87103) hold the level, the mode (`list` or `ask`) and at most `MAX_SITE_RULES` = 100 rules: an exact origin (`https://host[:port]`, no default port) or `*.domain`. The protocol crate owns the rule shape (`wire.rs::Site`), the matching (`sites.rs::SitesPolicy::allows`: an exact rule matches the identical origin, `*.d` matches `https` origins without a port on `d` and below) and the fixed denylist. Desktop builds `ProjectPolicy` from the settings and the read-only state (a hand-edited rule that fails validation is dropped), decides every call with it and checks every result: a `navigate` or `openTab` that ends on an origin the policy does not allow drops the tab and answers `ORIGIN_NOT_ALLOWED` (`session.rs::Session::arrive`). The extension holds the same policy, sent in `session.open` and in `session.policy` whenever it changes (after a settings save, on a project switch, before every tool call, after an approval), and enforces it where Desktop cannot: the target of a link, each redirect, a person's navigation in a session tab, the frames `readPage` reads. A session tab whose origin changes stays when the level is `browse` and the new origin is allowed; otherwise it leaves the session as at `view`.
4. **Fixed denylist.** Extension stores, password manager vaults, Google account pages, the Google Workspace admin console and the sign-in and account pages of large providers are never opened, whatever the rules say (`sites.rs::FIXED_DENYLIST`, generated into `fixtures/sites-v1.json` for the extension). Settings with such a site are refused, and `navigate({url})` to one is `ORIGIN_DENIED_FIXED`. The list is a judgement call, not complete, and the UI does not claim it is.
5. **Wildcards under the Public Suffix List.** A wildcard whose domain has no registrable part is refused (`psl::domain_str(domain).is_none()`, crate `psl` 2[^6], built-in list, no IO): `*.com`, `*.pl`, `*.co.uk` and `*.github.io` are refused, `*.atlassian.net` passes. IP addresses and a bare `*` are not sites at all.
6. **Approval of sites.** The first time the agent opens an allowed site in a Chrome profile, the extension asks the person in its panel (a first-use confirmation, kept per profile); in mode `ask` a site outside the rules waits for the same approval. Until then the call is `CONSENT_PENDING` and the badge shows `?`; a declined site is `CONSENT_DENIED` for the rest of the session. The panel does not open itself. An approval reaches Desktop as the event `site.approved`; in ask mode Desktop adds the origin as an exact rule without `build_urls` under the config lock (`settings.rs::BrowserSettings::approve`), so the person sees and removes it in Desktop, and always sends the policy back, which withdraws an approval Desktop did not store. Every approval is journaled (`site.approved {origin}`, [ADR-124](ADR-124-page-reading-and-data-protection.md) point 7).
7. **Fetch only during the agent's navigation.** The extension enables `Fetch` for documents at request and response stage just before its own `Page.navigate` and disables it after the main frame navigated, on every exit path. Only the tab's main frame is decided: a paused request of the main frame is checked against the policy (target and every redirect) and continued or failed, a decision not made within 2 seconds fails the request, and a paused request of any other frame is continued. A main-frame response with `content-disposition: attachment` is failed (`NAV_BLOCKED`). The guard runs only during the agent's own navigation in that tab; a person's navigation outside it is not paused.
8. **Downloads cancelled during agent operations.** While a browse operation runs and for 2 seconds after it, the extension cancels a download that `Page.downloadWillBegin` reported for a session tab, every download with the same URL, and a download without such a report whose referrer is a session tab's origin. A cancelled download is journaled as `download.blocked {tab}`, never with its address. Outside that window the listener does nothing.
9. **Capability `level.browse`.** The extension announces `CAPABILITY_LEVEL_BROWSE` in `ext.hello` (`consts.rs`). Desktop opens or moves a session to `browse` only on a link that announced it (`channel.rs`, `ProjectPolicy::wire`); an older extension gets `view` and the extension refuses the browse operations itself. This closes the check [ADR-123](ADR-123-browser-protocol-contract-between-repositories.md) deferred.

## Consequences

- The agent can reach any page linked from an allowed site and stay there only while the site is allowed. A link the agent itself posted on an allowed site, or a site that echoes text into a link, is a channel out of the conversation (RM-86955 risk R12 Z3); it is accepted.
- The `build_urls` flag lets text from the conversation reach one exact site in an address. The person sets it per site, knowing the site receives it.
- Ask mode trades the allowlist for approvals during work, with the risk that the person approves without reading. The panel shows the host in large type and the line "Read the site name before you approve."
- Enforcement of redirects, frames and downloads lives in the extension's code. A bug there is outside what Desktop can check; Desktop still checks the origin of every result.

## Alternatives rejected

- **A mode without site limits**: rejected in RM-86955 ticket 03.
- **Addresses from the model on allowed sites**: an address is a channel for data; only the start address and sites with the flag accept one.
- **Fetch enabled for the whole session**: it would pause the person's own navigation and keep requests waiting on a service worker that can stop.
- **Wildcards with `build_urls`**: a wildcard admits hosts reached by link, never a host the model names.

[^1]: Chrome DevTools Protocol, `Fetch` domain (`Fetch.enable`, `Fetch.requestPaused`, `Fetch.continueRequest`, `Fetch.failRequest`): https://chromedevtools.github.io/devtools-protocol/tot/Fetch/

[^2]: Public Suffix List: https://publicsuffix.org/

[^3]: Chrome DevTools Protocol, `Page.downloadWillBegin`: https://chromedevtools.github.io/devtools-protocol/tot/Page/#event-downloadWillBegin

[^4]: `chrome.downloads.onDeterminingFilename`: https://developer.chrome.com/docs/extensions/reference/api/downloads#event-onDeterminingFilename

[^5]: MCP tool annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`): https://modelcontextprotocol.io/specification/2025-06-18/schema#toolannotations

[^6]: Crate `psl`, functions over a compiled-in Public Suffix List: https://docs.rs/psl/latest/psl/
