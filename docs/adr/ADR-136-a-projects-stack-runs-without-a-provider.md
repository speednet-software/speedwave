# ADR-136: A project's stack runs without a provider

> **Status:** Proposed; superseded in part by ADR-146: the readiness of a project (decision 6)
> **Date:** 2026-12-29
> **Context:** ADR-073 made "no LLM provider" a state in which the compose render of `claude` refuses. Six places in the backend grew around that refusal and skipped the start or the render for a project without a provider (the project switch, the add-project callback, `start_containers`, the System Health start, the render of a new project, and the restore after an update). The skipped start was recorded as done (`containers_started = true`), nothing started the stack after the first provider was saved, and the settings bar could not apply the change because Apply needs a running stack. The first provider was a special case in the bar, the chat and System Health instead of an ordinary settings change.

## Decision

1. **The render succeeds without a provider.** `compose/llm.rs` has a third route, `NoProvider`, next to `Proxy` and `Direct`. `claude` gets `ANTHROPIC_BASE_URL` pointing at the proxy, `ANTHROPIC_MODEL` and the four `ANTHROPIC_DEFAULT_*_MODEL` variables set to `none/none` (a model no route serves), the placeholder token `sk-no-key-required` that local providers already use, and the proxy caller header. No Anthropic key, no OAuth credential and no provider key reaches `claude`: `anthropic_provider_active` is false for an unconfigured config, so a key left in the secret store by an earlier provider is not staged.
2. **The proxy has no route without a provider.** `render_proxy_config_full` writes an empty `routes` list when `LlmConfig::is_unconfigured()`; the `anthropic` passthrough route is not rendered. A passthrough route without a token would send the prompt to `api.anthropic.com` that the user never chose.
3. **The proxy answers locally when it has no route at all.** `forward.rs::reject_without_provider` answers `POST /v1/messages` with 400 and an Anthropic-format error before any scan or forward:

   ```json
   {"type":"error","error":{"type":"invalid_request_error","message":"No LLM provider selected. Choose one in Speedwave Desktop → Projects → your project → LLM configurations."}}
   ```

   A request whose model has no route while other routes exist keeps the 404 `no route for model`. `count_tokens` keeps its synthetic answer.
4. **A project's stack starts without a provider.** No path that starts a stack checks for a provider: `setup_wizard::start_containers` (behind the `start_containers` command, which the setup wizard step "start containers" and `ProjectStateService.ensureContainersRunning` call), `start_project` in System Health, and `reconcile.rs::restore_one_project` after an update. `project::render_new_project` renders the compose file of a new project without one. `defer_container_start` is removed. Which project starts when is decided by [ADR-135](ADR-135-chat-tab-project-and-default-project.md), not here: the default project at app start (`ProjectStateService.init`), another project when a tab opens in it or a saved card returns to it (`ProjectStateService.ensureStarted`), and `containers_cmd::add_project` starts no stack. The project switch named in the context is gone with ADR-135. Starting every registered project at app start is not part of this ADR.
5. **The provider check moved to the session.** `speedwave_runtime::api::compose::ensure_provider_selected(project)` resolves the project and refuses with the messages of the render guard ("No LLM provider selected. Run `speedwave login` ..." after a logout, "No LLM provider configured for this project. ..." for a never-configured project). `speedwave` calls it before it attaches to a running stack and before it starts one. `speedwave login` does not call it: it is the way out of the state.
6. **The UI state stays.** `AuthReadiness::NoProvider` and `provider_configured` stay and drive the chat lock "choose a provider" of the tabs of that project. The first provider is an ordinary settings change: the plan lists `claude` and `proxy` as changed, Apply recreates them, and the chat unlocks when the backend reports the stack running with the provider applied (`get_pending_changes`: `plan.stack_running` and not `plan.provider_pending`, a field `settings::plan` sets when the `LLM provider` input of `claude` changed; `get_auth_status`: `provider_configured`). The PII NER detector keeps its condition and does not start for a project without a provider.

## Consequences

- ADR-073 is replaced in part: the "No-provider state" paragraph that says the render refuses and `claude` does not start holds no more. The rest of ADR-073 stands.
- `LlmConfig::is_unconfigured()` stays the single discriminator. `is_logged_out()` only picks the wording of the session refusal.
- A stack without a provider runs `proxy`, `claude` and the hub of its project and sends nothing to an LLM provider. An exec into `claude` that tries a model call gets the local error of decision 3.
- The rule "No save opens a dialog or restarts containers by itself" stays without an exception: the first provider waits in the bar for Apply like any other change.
- The bar does not change for stopped stacks: with the stack stopped, the settings apply at the next start (ADR-132).
