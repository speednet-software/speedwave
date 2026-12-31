import {
  applyPendingChangesAndWait,
  defaultProjectName,
  requestBackendRestart,
  waitForChatApply,
} from './shell';
import { activeTabId, chatSpawn, waitForReadySession } from './spawn-args';
import { defaultProjectSlug, filterByProject, openProjects } from './projects';
import { invokeCommand } from './tauri-invoke';
import type { LlmConfigResponse } from '../../src/src/app/models/llm';

function requireEnv(name: string): string {
  const value = process.env[name];
  if (!value) {
    throw new Error(`${name} is not set — export it (e.g. \`set -a && source .env\`)`);
  }
  return value;
}

export function requireOpenrouterModel(): string {
  return requireEnv('OPENROUTER_MODEL');
}

export function requireOpenrouterKey(): string {
  return requireEnv('OPENROUTER_API_KEY');
}

export function requireAnthropicKey(): string {
  return requireEnv('ANTHROPIC_API_KEY');
}

export function requireLocalLlm(): { baseUrl: string; apiKey: string; model: string } {
  return {
    baseUrl: requireEnv('LOCAL_LLM_BASE_URL'),
    apiKey: requireEnv('LOCAL_LLM_API_KEY'),
    model: requireEnv('LOCAL_LLM_MODEL'),
  };
}

async function openProjectSection(section: string, appears: string): Promise<void> {
  await openProjects();
  await selectProjectRow(await defaultProjectName());
  await clickUntil(`[data-testid="project-tab-${section}"]`, appears, {
    timeout: 25_000,
    timeoutMsg: `${appears} never appeared after opening the ${section} subsection of the default project`,
  });
}

async function selectProjectRow(project: string): Promise<void> {
  await browser.waitUntil(
    async () => {
      const row = await $(`[data-testid="project-list-select-${project}"]`);
      if ((await row.getAttribute('aria-current')) === 'true') return true;
      await row.click();
      return false;
    },
    {
      timeout: 25_000,
      interval: 500,
      timeoutMsg: `the Projects view never selected '${project}'`,
    }
  );
}

export async function openLlmSettings(): Promise<void> {
  await openProjectSection('llm', '[data-testid="settings-llm-provider-anthropic"]');
}

export async function leaveLlmSettings(): Promise<void> {
  await (await $('[data-testid="nav-chat"]')).click();
  await browser.waitUntil(
    async () => {
      const discard = await $('[data-testid="unsaved-discard-btn"]');
      if (await discard.isExisting()) await discard.click().catch(() => undefined);
      return !(await $('[data-testid="projects-title"]').isExisting());
    },
    {
      timeout: 15_000,
      timeoutMsg: 'projects-title still shown after nav-chat and discarding unsaved changes',
    }
  );
}

export async function storedProviderModel(providerId: string): Promise<string | null> {
  const config = await defaultProjectLlmConfig();
  return config.providers?.find((p) => p.id === providerId)?.model ?? null;
}

export async function configureOpenRouter(apiKey: string): Promise<void> {
  const refresh = '[data-testid="settings-llm-extra-refresh-openrouter"]';
  await browser.waitUntil(
    async () => {
      const keyInput = await $('[data-testid="settings-llm-extra-key-openrouter"]');
      if (!(await keyInput.isExisting())) {
        const select = await $('[data-testid="settings-llm-extra-select-openrouter"]');
        if ((await select.getAttribute('aria-checked')) !== 'true') await select.click();
        return false;
      }
      if ((await keyInput.getValue()) !== apiKey) await keyInput.setValue(apiKey);
      return (await keyInput.getValue()) === apiKey && (await $(refresh).isEnabled());
    },
    { timeout: 20_000, interval: 500, timeoutMsg: 'OpenRouter key never stuck in its input' }
  );

  await (await $(refresh)).click();
  const success = await $('[data-testid="settings-llm-extra-test-success-openrouter"]');
  const orError = await $('[data-testid="settings-llm-extra-discovery-error-openrouter"]');
  await browser.waitUntil(
    async () => (await success.isExisting()) || (await orError.isExisting()),
    { timeout: 60_000, timeoutMsg: 'OpenRouter connection test never settled' }
  );
  if (await orError.isExisting()) {
    throw new Error(`OpenRouter connection test failed: ${await orError.getText()}`);
  }

  await saveProvider();
}

export async function configureAnthropicApiKey(apiKey: string): Promise<void> {
  await openAnthropicApiKeyPanel();

  const save = '[data-testid="settings-api-key-save"]';
  await browser.waitUntil(
    async () => {
      const input = await $('[data-testid="settings-api-key"]');
      if (!(await input.isExisting())) return false;
      if ((await input.getValue()) !== apiKey) await input.setValue(apiKey);
      return (await input.getValue()) === apiKey && (await $(save).isEnabled());
    },
    { timeout: 20_000, interval: 500, timeoutMsg: 'the Anthropic key never stuck in its input' }
  );
  await (await $(save)).click();
  await browser.waitUntil(async () => (await storedAnthropic()).kind === 'anthropic_api_key', {
    timeout: 30_000,
    interval: 500,
    timeoutMsg: 'the anthropic entry never got the anthropic_api_key kind after saving the key',
  });
  await browser.waitUntil(apiKeyConnected, {
    timeout: 30_000,
    interval: 500,
    timeoutMsg: 'auth-status-value never showed connected via api key after saving the key',
  });
  await restartAfterKeyChange(true);
  await browser.waitUntil(apiKeyConnected, {
    timeout: 60_000,
    interval: 500,
    timeoutMsg: 'auth-status-value never showed connected via api key after the backend restart',
  });
}

export async function removeAnthropicApiKey(): Promise<void> {
  let removed = false;
  try {
    await openAnthropicApiKeyPanel();
    const remove = '[data-testid="settings-api-key-remove"]';
    if (await $(remove).isEnabled()) {
      await (await $(remove)).click();
      await browser.waitUntil(async () => !(await $(remove).isEnabled()), {
        timeout: 15_000,
        interval: 500,
        timeoutMsg: 'the saved api key is still present after remove',
      });
      removed = true;
    }
  } finally {
    await restartAfterKeyChange(removed);
  }
}

async function storedAnthropic(): Promise<{ kind: string | null; active: boolean }> {
  const config = await defaultProjectLlmConfig();
  return {
    kind: config.providers?.find((p) => p.id === 'anthropic')?.kind ?? null,
    active: config.active?.provider_id === 'anthropic',
  };
}

async function defaultProjectLlmConfig(): Promise<LlmConfigResponse> {
  const project = await defaultProjectName();
  const result = await invokeCommand<LlmConfigResponse>('get_llm_config', { project });
  if (!result.ok) {
    throw new Error(`get_llm_config for project ${project} failed: ${result.reason}`);
  }
  return result.value;
}

async function restartAfterKeyChange(keyChanged: boolean): Promise<void> {
  if (keyChanged && (await storedAnthropic()).active) {
    await applyPendingChangesAndWait();
  } else {
    await requestBackendRestart();
  }
}

async function openAnthropicApiKeyPanel(): Promise<void> {
  await openLlmSettings();
  await $('[data-testid="settings-llm-provider-anthropic"]').waitForExist({ timeout: 15_000 });
  await clickUntil(
    '[data-testid="settings-llm-provider-anthropic"]',
    '[data-testid="settings-auth-method-api-key"]',
    { timeout: 20_000, timeoutMsg: 'the Anthropic auth method switch never appeared' }
  );
  await clickUntil(
    '[data-testid="settings-auth-method-api-key"]',
    '[data-testid="settings-api-key"]',
    { timeout: 20_000, timeoutMsg: 'the Anthropic api key input never appeared' }
  );
}

async function authPillText(): Promise<string> {
  const pill = await $('[data-testid="auth-status-value"]');
  if (!(await pill.isExisting())) return '';
  return (await pill.getText()).trim();
}

async function apiKeyConnected(): Promise<boolean> {
  if (!(await authPillText()).includes('connected')) return false;
  const method = await $('[data-testid="auth-status-method"]');
  return (await method.isExisting()) && (await method.getText()).trim() === 'api key';
}

async function clickUntil(
  target: string,
  appears: string,
  opts: { timeout: number; timeoutMsg: string }
): Promise<void> {
  await browser.waitUntil(
    async () => {
      if (await $(appears).isExisting()) return true;
      await (await $(target)).click();
      return await $(appears).isExisting();
    },
    { timeout: opts.timeout, interval: 500, timeoutMsg: opts.timeoutMsg }
  );
}

const LOCAL_TEST_SUCCESS = '[data-testid="settings-llm-test-success"]';
const LOCAL_TEST_FAILURES = [
  '[data-testid="settings-llm-discovery-error"]',
  '[data-testid="settings-llm-messages-endpoint-warning"]',
];

export async function waitForLocalConnectionTestOutcome(timeout = 60_000): Promise<string | null> {
  await browser.waitUntil(
    async () => {
      for (const outcome of [LOCAL_TEST_SUCCESS, ...LOCAL_TEST_FAILURES]) {
        if (await $(outcome).isExisting()) return true;
      }
      return false;
    },
    { timeout, timeoutMsg: 'local connection test never settled' }
  );
  for (const failure of LOCAL_TEST_FAILURES) {
    const el = await $(failure);
    if (await el.isExisting()) return await el.getText();
  }
  return null;
}

export async function configureLocalProvider(baseUrl: string, apiKey: string): Promise<void> {
  const selectBtn = await $('[data-testid="settings-llm-provider-local"]');
  await selectBtn.waitForExist({ timeout: 10_000 });
  await selectBtn.click();

  const baseUrlInput = await $('[data-testid="settings-llm-base-url"]');
  await baseUrlInput.waitForExist({ timeout: 5_000 });
  await baseUrlInput.setValue(baseUrl);

  const keyInput = await $('[data-testid="settings-llm-api-key"]');
  await keyInput.waitForExist({ timeout: 5_000 });
  await keyInput.setValue(apiKey);

  await (await $('[data-testid="settings-llm-refresh"]')).click();
  const failure = await waitForLocalConnectionTestOutcome();
  if (failure) throw new Error(`local connection test failed: ${failure}`);

  await saveProvider();
}

export async function pickComposerModel(catalogId: string): Promise<void> {
  const search = await $('[data-testid="model-selector-search"]');
  await browser.waitUntil(
    async () => {
      if (await search.isExisting()) return true;
      await (await $('[data-testid="composer-model-badge"]')).click();
      return await search.isExisting();
    },
    { timeout: 30_000, interval: 1_000, timeoutMsg: 'model selector never opened' }
  );
  await search.setValue(catalogId);
  const option = await $(`[data-testid="model-selector-option-${catalogId}"]`);
  await option.waitForExist({
    timeout: 30_000,
    timeoutMsg: `model option ${catalogId} never appeared in the composer selector`,
  });
  await option.click();
  await browser.waitUntil(async () => !(await search.isExisting()), {
    timeout: 10_000,
    timeoutMsg: 'model selector never closed after the pick',
  });
}

export async function useCheapOpenRouterModel(): Promise<void> {
  const model = requireOpenrouterModel();
  await pickComposerModel(model);
  await waitForChatApply();
  await browser.waitUntil(
    async () =>
      (await (await $('[data-testid="composer-model-badge"]')).getText()).trim() === model,
    { timeout: 30_000, timeoutMsg: `composer-model-badge never settled on ${model}` }
  );
}

export async function saveProvider(): Promise<void> {
  const saveBtn = '[data-testid="settings-llm-save"]';
  await browser.waitUntil(async () => await $(saveBtn).isEnabled(), {
    timeout: 10_000,
    timeoutMsg: 'Save button did not become enabled',
  });
  await (await $(saveBtn)).click();
  await (await $('[data-testid="settings-llm-saved"]')).waitForExist({ timeout: 15_000 });
}

export async function openChat(timeoutMs = 180_000): Promise<void> {
  const nav = await $('[data-testid="nav-chat"]');
  await nav.waitForExist({ timeout: 15_000 });
  await nav.click();
  await $('[data-testid="chat-view"]').waitForExist({ timeout: timeoutMs });
}

export async function openUsage(project?: string): Promise<void> {
  await (await $('[data-testid="nav-usage"]')).click();
  await $('[data-testid="usage-title"]').waitForExist({ timeout: 10_000 });
  const chosen = project ?? (await defaultProjectSlug());
  if (chosen) await filterByProject(chosen);
  await $('[data-testid="llm-usage"]').waitForExist({ timeout: 10_000 });
}

export async function openIntegrations(): Promise<void> {
  await openProjectSection('integrations', '[data-testid="integrations-body"]');
}

export async function rowStatus(service: string): Promise<string> {
  const status = await $(`[data-testid="integrations-row-${service}"]`).$(
    '[data-testid="integrations-row-status"]'
  );
  return (await status.getText()).trim();
}

export async function toggleIntegration(service: string): Promise<void> {
  const toggle = await $(`[data-testid="integrations-row-toggle-${service}"]`);
  await toggle.waitForExist({ timeout: 10_000 });
  await toggle.click();
}

export async function sendMessageNoWait(text: string): Promise<void> {
  await $('[data-testid="chat-input"]').waitForExist({ timeout: 15_000 });
  await browser.waitUntil(
    async () => {
      const input = await $('[data-testid="chat-input"]');
      if (!(await input.isExisting())) return false;
      if ((await input.getValue()) !== text) await input.setValue(text);
      return await $('[data-testid="chat-send"]').isEnabled();
    },
    { timeout: 60_000, interval: 500, timeoutMsg: 'chat-send never became enabled' }
  );
  await (await $('[data-testid="chat-send"]')).click();
}

export async function queueMessageViaEnter(text: string): Promise<void> {
  await waitForReadySession();
  const input = await $('[data-testid="chat-input"]');
  await input.waitForExist({ timeout: 15_000 });
  await input.setValue(text);
  await browser.waitUntil(
    async () =>
      (await $('[data-testid="chat-stop"]').isExisting()) ||
      (await $('[data-testid="chat-send"]').isEnabled()),
    {
      timeout: 60_000,
      timeoutMsg: 'the composer never accepted a message, the session start never finished',
    }
  );
  await browser.execute(() => {
    const ta = document.querySelector('[data-testid="chat-input"]') as HTMLTextAreaElement | null;
    if (!ta) return;
    ta.focus();
    ta.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    );
  });
}

export async function waitForTurnComplete(responseTimeoutMs = 180_000): Promise<void> {
  await browser.waitUntil(
    async () =>
      !(await $('[data-testid="chat-message-list-streaming"]').isExisting()) &&
      !(await $('[data-testid="chat-message-list-awaiting"]').isExisting()) &&
      !(await $('[data-testid="chat-stop"]').isExisting()) &&
      (await $('[data-testid="chat-send"]').isExisting()),
    { timeout: responseTimeoutMs, interval: 1_000, timeoutMsg: 'chat response never completed' }
  );
}

export async function waitForTurnStart(timeoutMs = 90_000): Promise<void> {
  await browser.waitUntil(
    async () =>
      (await $('[data-testid="chat-message-list-streaming"]').isExisting()) ||
      (await $('[data-testid="chat-message-list-awaiting"]').isExisting()) ||
      (await $('[data-testid="chat-stop"]').isExisting()),
    { timeout: timeoutMs, timeoutMsg: 'chat turn never started streaming' }
  );
}

export async function sendMessageAndWait(text: string, responseTimeoutMs = 180_000): Promise<void> {
  await sendMessageNoWait(text);
  await waitForTurnStart();
  await waitForTurnComplete(responseTimeoutMs);
}

export async function modelRowsUnpriced(model: string, timeoutMs = 30_000): Promise<boolean> {
  const sel = `[data-testid="llm-usage-row"][data-model$="${model}"]`;
  try {
    await browser.waitUntil(
      async () => {
        if ((await $$(sel).getElements()).length > 0) return true;
        await (await $('[data-testid="nav-chat"]')).click();
        await openUsage();
        return (await $$(sel).getElements()).length > 0;
      },
      { timeout: timeoutMs, interval: 2_000, timeoutMsg: 'no row' }
    );
  } catch {
    const all = await $$('[data-testid="llm-usage-row"]').getElements();
    const models: (string | null)[] = [];
    for (const r of all) {
      models.push(await r.getAttribute('data-model'));
    }
    throw new Error(
      `usage dashboard never showed a row ending in "${model}". Rendered data-model values: ${JSON.stringify(models)}`
    );
  }
  const rows = await $$(sel).getElements();
  for (const row of rows) {
    const cost = await row.$('[data-testid="llm-usage-row-cost"]').getText();
    if (!cost.includes('—')) return false;
  }
  return true;
}

export async function readUsd(selector: string): Promise<number | null> {
  const el = await $(selector);
  if (!(await el.isExisting())) return null;
  const match = (await el.getText()).trim().match(/\$([0-9]+(?:\.[0-9]+)?)/);
  return match ? parseFloat(match[1]) : null;
}

export async function waitForUsd(
  selector: string,
  opts: { timeout: number; interval: number; timeoutMsg: string }
): Promise<number> {
  let resolved: number | null = null;
  await browser.waitUntil(async () => {
    const value = await readUsd(selector);
    if (value === null) return false;
    resolved = value;
    return true;
  }, opts);
  if (resolved === null) throw new Error(`waitForUsd resolved without a value for ${selector}`);
  return resolved;
}

export async function waitForDashboardUsd(opts: {
  timeout: number;
  interval: number;
  timeoutMsg: string;
}): Promise<number> {
  const deadline = Date.now() + opts.timeout;
  let value: number | null = null;
  for (;;) {
    await openUsage();
    value = await readUsd('[data-testid="llm-usage-card-cost"]');
    if (value !== null) return value;
    if (Date.now() >= deadline) throw new Error(opts.timeoutMsg);
    await (await $('[data-testid="nav-chat"]')).click();
    await browser.pause(opts.interval);
  }
}

export async function waitForFooterToReconcile(
  target: number,
  tol: number,
  opts: { timeout: number; interval: number; timeoutMsg: string }
): Promise<number> {
  let resolved: number | null = null;
  await browser.waitUntil(async () => {
    const value = await readUsd('[data-testid="session-stats"]');
    if (value === null) return false;
    if (Math.abs(value - target) > tol) return false;
    resolved = value;
    return true;
  }, opts);
  if (resolved === null) throw new Error(opts.timeoutMsg);
  return resolved;
}

export async function staysUnpriced(selector: string, windowMs = 15_000): Promise<boolean> {
  const deadline = Date.now() + windowMs;
  while (Date.now() < deadline) {
    if ((await readUsd(selector)) !== null) return false;
    await browser.pause(1_000);
  }
  return (await readUsd(selector)) === null;
}

export async function lastAssistantText(): Promise<string> {
  const messages = await $$('[data-testid="chat-message"][data-role="assistant"]').getElements();
  if (messages.length === 0) return '';
  const last = messages[messages.length - 1];
  const blocks = await last.$$('app-text-block').getElements();
  const parts: string[] = [];
  for (const block of blocks) {
    parts.push(await block.getText());
  }
  return parts.join('\n').trim();
}

export async function assistantMessageCount(): Promise<number> {
  return (await $$('[data-testid="chat-message"][data-role="assistant"]').getElements()).length;
}

export async function conversationText(): Promise<string> {
  const messages = await $$('[data-testid="chat-message"]').getElements();
  const parts: string[] = [];
  for (const msg of messages) {
    parts.push(await msg.getText());
  }
  return parts.join('\n');
}

export async function waitForConversationLoaded(min = 1, timeoutMs = 30_000): Promise<void> {
  await browser.waitUntil(async () => (await assistantMessageCount()) >= min, {
    timeout: timeoutMs,
    interval: 500,
    timeoutMsg: `chat window never loaded ${min}+ prior assistant message(s)`,
  });
}

export async function openHistory(): Promise<void> {
  await (await $('[data-testid="chat-header-history"]')).click();
  await $('[data-testid="conversations-sidebar"]').waitForExist({ timeout: 10_000 });
  await $('[data-testid="conversations-sidebar-row"]').waitForExist({
    timeout: 15_000,
    timeoutMsg: 'the history sidebar listed no conversation',
  });
}

export async function resumeNewestConversation(): Promise<void> {
  await openHistory();
  const rows = await $$('[data-testid="conversations-sidebar-row"]').getElements();
  if (rows.length === 0) throw new Error('no conversations in history to resume');
  const resume = await rows[0].$('[data-testid^="conversation-resume-"]');
  await resume.click();
}

export async function startNewConversation(): Promise<void> {
  const tabId = await activeTabId();
  const mark = tabId === null ? null : await chatSpawn(tabId);
  await browser.keys([process.platform === 'darwin' ? 'Meta' : 'Control', 'r']);
  const confirm = await $('[data-testid="restart-confirm-restart"]');
  await confirm.waitForExist({ timeout: 2_000 }).catch(() => undefined);
  if (await confirm.isExisting()) await confirm.click();
  await waitForReadySession(mark);
}
