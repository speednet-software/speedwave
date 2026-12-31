# ADR-144: Workers read credentials on every call

> **Status:** Proposed
> **Date:** 2026-12-30
> **Context:** A worker read its `/tokens` files once at start and built its API client with the credentials inside. A worker that started without a file stayed "not configured" until a restart, and a changed token, address or key list reached the running worker only because the runtime recreated the container when a digest of its credential files changed (`SPW_CREDENTIALS_DIGEST`), which the plan of ADR-132 listed as "needs restart". Each worker read its files in its own way, and nothing in one place knew the current value.

## Decision

1. **One module reads the files.** `mcp-servers/shared/src/credentials.ts` reads the declared fields from `tokensDir()` on every call. It tells a missing or empty file from a read error (`CredentialsReadError`, which names the field and never the directory or the value) and logs no value.
2. **`bootWorker` takes a declaration instead of an init function.** A worker passes `credentials` (the required and optional file names) and `makeClient`. The tools receive `getClient()`, which reads the files on each call and builds a new client only when their content changed (`client-getter.ts`). A worker never reads `/tokens` once at start and never keeps credentials in a long-lived client.
3. **"Not configured" is the answer of a call.** A missing required file makes that call fail with the not-configured message of ADR-034 decision 1 (`NotConfiguredError`); the next call reads the files again, so a worker started without credentials works as soon as they are written, and removed credentials fail the next call.
4. **The start-up connection test is removed.** A worker no longer tests its service at start (`backgroundConnectionTest`) and the worker init retry (`retryAsync`) is gone with the init function. The health check of a worker reads the credentials through the same getter. SharePoint keeps its own tracker for the site id resolve.
5. **The runtime drops the digest.** `SPW_CREDENTIALS_DIGEST`, `collect_credentials_digests`, `apply_credentials_digests` and the `CREDENTIALS` input of the fingerprint are removed for built-in and plugin workers. A changed credential is staged into the running container (`restage_container_secrets`, `speedwave secret set`) and is not a restart reason.
6. **The plugin contract has no manifest field.** A plugin worker reads `/tokens` on every call. Speedwave does not check that a plugin does so.

## Consequences

- ADR-034 is replaced in part: decision 2 (the init retry) and the background `testConnection` of the GitLab paragraph of "How it behaves" no longer hold. Decision 1 (the error guidance and `notConfiguredMessage`) stands.
- ADR-071 point 12 (a Slack sign-in needs a Desktop restart because the worker reads `access_token` once at start) no longer holds: the worker reads it on every call. Its mention of `VOLATILE_CREDENTIAL_FILES` and `SPW_CREDENTIALS_DIGEST` no longer holds either, because the digest is gone.
- ADR-105 decision 12 (link types "cached per client") no longer holds: the Jira domain is built per tool call (`withDomain`), so the link types are read once per tool call.
- ADR-111 decision 5 and ADR-120 decision 4 name `VOLATILE_CREDENTIAL_FILES` as the reason a written file recreates no container. The reason is now that these files are not an input of the fingerprint; the effect is the same.
- ADR-132 decision 2 lists "a worker's credentials" among the inputs one service owns, and decision 9 lets a secret enter a fingerprint through the worker credentials digest and names `VOLATILE_CREDENTIAL_FILES`. Neither holds any longer: worker credentials are not an input, and a secret enters a fingerprint only as the sealed bytes of the LLM provider keys or as the host bridge auth token, both inside a salted hash. The rest of both decisions stands.
- A change of the GitLab host address (`tokens/gitlab/host_url`) still recreates `claude` and `proxy`, because the git host configuration in those containers is built from it (`git_allowlist::forge_host_in`, called from `compose/proxy.rs`, and the git hosts in the fingerprint input). It is the one exception to "no restart after a changed address".
- The text of ADR-071, ADR-105, ADR-111, ADR-120 and ADR-132 is unchanged.
- The first `compose up` after the update recreates every worker once, because the digest entry leaves the compose file. After that, credential changes recreate nothing.
- A plugin worker that still reads `/tokens` at start keeps its old credentials until the container restarts or the plugin is updated. The plan does not show it as a pending restart.
- A tool call costs one read of a few small files and, when they changed, one new client. A client carries no state that must outlive a call, except the SharePoint site id, which `createSharePointClient` keeps per raw `site_id`.
- A worker has no "not configured" state at start, so a start with missing credentials is not a failed start, SharePoint included (ADR-034 had it exit non-zero), and the hub's `ping` succeeds; the call says what is missing.
- The secret values are read on each call from the tmpfs mount of the container; they are not cached across a content change and are not logged.
