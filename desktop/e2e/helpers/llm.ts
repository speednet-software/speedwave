import { applyPendingChangesAndWait, requestBackendRestart } from './shell';
import { activeTabId, chatSpawn, waitForReadySession } from './spawn-args';
import { defaultProjectSlug, openProjects } from './projects';
import { invokeOr } from './tauri-invoke';

const OPENROUTER_NAME = 'e2e OpenRouter';
const ANTHROPIC_KEY_NAME = 'e2e Anthropic key';
export const LOCAL_CONFIGURATION = 'e2e local server';

export interface StoredConfiguration {
  id: string;
  kind: string;
  name: string;
  model: string | null;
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

export async function openLlmSettings(): Promise<void> {
  await openProjectSection('llm', '[data-testid="llm-add-configuration"]');
}

function requireEnv(name: string): string {
  const value = process.env[name];
  if (!value) {
    throw new Error(`${name} is not set: export it (e.g. \`set -a && source .env\`)`);
  }
  return value;
}

async function openProjectSection(section: string, appears: string): Promise<void> {
  await openProjects();
  await clickUntil(`[data-testid="project-tab-${section}"]`, appears, {
    timeout: 25_000,
    timeoutMsg: `${appears} never appeared after opening the ${section} subsection of the default project`,
  });
}

export async function leaveLlmSettings(): Promise<void> {
  await (await $('[data-testid="nav-chat"]')).click();
  await browser.waitUntil(async () => !(await $('[data-testid="projects-title"]').isExisting()), {
    timeout: 15_000,
    timeoutMsg: 'projects-title still shown after nav-chat',
  });
}

export async function openAddConfigurationForm(kind: string): Promise<void> {
  await clickUntil('[data-testid="llm-add-configuration"]', `[data-testid="llm-add-${kind}"]`, {
    timeout: 20_000,
    timeoutMsg: `the add menu never offered ${kind}`,
  });
  await (await $(`[data-testid="llm-add-${kind}"]`)).click();
  await $('[data-testid="llm-configuration-form"]').waitForExist({
    timeout: 15_000,
    timeoutMsg: `the ${kind} form never opened`,
  });
}

export async function configureOpenRouter(apiKey: string): Promise<void> {
  if (await $(configurationRow('open_router')).isExisting()) {
    await openRowForm('open_router', 'llm-action-edit');
  } else {
    await openAddConfigurationForm('open_router');
    await typeInto('llm-config-name', OPENROUTER_NAME);
  }
  await typeInto('llm-config-api-key', apiKey);
  await (await $('[data-testid="llm-config-test"]')).click();
  const failure = await waitForConnectionTestOutcome('OpenRouter');
  if (failure) throw new Error(`OpenRouter connection test failed: ${failure}`);
  await chooseConfigurationModel(requireOpenrouterModel());
  await saveConfigurationForm();
  await makeDefaultPair(OPENROUTER_NAME);
}

export async function configureAnthropicApiKey(apiKey: string): Promise<void> {
  await openLlmSettings();
  if (await $(configurationRow('anthropic_api_key')).isExisting()) {
    await openRowForm('anthropic_api_key', 'llm-action-replace-key');
  } else {
    await openAddConfigurationForm('anthropic_api_key');
    await typeInto('llm-config-name', ANTHROPIC_KEY_NAME);
  }
  await typeInto('llm-config-api-key', apiKey);
  await saveConfigurationForm();
  await makeDefaultPair(ANTHROPIC_KEY_NAME);
  await browser.waitUntil(async () => (await activeKind()) === 'anthropic_api_key', {
    timeout: 30_000,
    interval: 500,
    timeoutMsg: 'the default pair never moved to the Anthropic API key configuration',
  });
  await restartAfterKeyChange(true);
}

export async function removeAnthropicApiKey(): Promise<void> {
  let removed = false;
  try {
    await openLlmSettings();
    removed = await removeConfiguration('anthropic_api_key');
  } finally {
    await restartAfterKeyChange(removed);
  }
}

export async function removeConfiguration(kind: string): Promise<boolean> {
  const stored = (await configurationOfKind(kind)) !== null;
  if (stored) {
    await $(configurationRow(kind)).waitForExist({
      timeout: 15_000,
      timeoutMsg: `the ${kind} configuration never showed in the list`,
    });
    await (await $(`${configurationRow(kind)} [data-testid="llm-action-remove"]`)).click();
    await (await $(`${configurationRow(kind)} [data-testid="llm-action-remove-confirm"]`)).click();
    await browser.waitUntil(async () => !(await $(configurationRow(kind)).isExisting()), {
      timeout: 15_000,
      interval: 500,
      timeoutMsg: `the ${kind} configuration is still listed after remove`,
    });
  }
  return stored;
}

export async function configurationOfKind(kind: string): Promise<StoredConfiguration | null> {
  const list = await invokeOr<{ configurations: StoredConfiguration[] } | null>(
    null,
    'list_llm_configurations',
    { project: await defaultProjectSlug() }
  );
  return list?.configurations.find((c) => c.kind === kind) ?? null;
}

export async function anthropicAuthMethod(): Promise<'oauth' | 'api key'> {
  return (await activeKind()) === 'anthropic_api_key' ? 'api key' : 'oauth';
}

async function activeKind(): Promise<string | null> {
  const project = await defaultProjectSlug();
  const pair = await invokeOr<{ configuration_id: string } | null>(null, 'get_default_llm_pair', {
    project,
  });
  const list = await invokeOr<{ configurations: { id: string; kind: string }[] } | null>(
    null,
    'list_llm_configurations',
    { project }
  );
  return list?.configurations.find((c) => c.id === pair?.configuration_id)?.kind ?? null;
}

async function restartAfterKeyChange(keyChanged: boolean): Promise<void> {
  if (keyChanged && (await activeKind()) !== null) {
    await applyPendingChangesAndWait();
  } else {
    await requestBackendRestart();
  }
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

export async function waitForLocalConnectionTestOutcome(timeout = 60_000): Promise<string | null> {
  return waitForConnectionTestOutcome('local', timeout);
}

async function waitForConnectionTestOutcome(
  what: string,
  timeout = 60_000
): Promise<string | null> {
  const success = '[data-testid="llm-config-test-ok"]';
  const failure = '[data-testid="llm-config-test-error"]';
  await browser.waitUntil(
    async () => (await $(success).isExisting()) || (await $(failure).isExisting()),
    { timeout, timeoutMsg: `${what} connection test never settled` }
  );
  const error = await $(failure);
  return (await error.isExisting()) ? await error.getText() : null;
}

export async function configureLocalProvider(local: {
  baseUrl: string;
  apiKey: string;
  model: string;
}): Promise<void> {
  await openAddConfigurationForm('local');
  await typeInto('llm-config-name', LOCAL_CONFIGURATION);
  await typeInto('llm-config-base-url', local.baseUrl);
  if (local.apiKey) await typeInto('llm-config-api-key', local.apiKey);
  await (await $('[data-testid="llm-config-test"]')).click();
  const failure = await waitForLocalConnectionTestOutcome();
  if (failure) throw new Error(`local connection test failed: ${failure}`);
  await chooseConfigurationModel(local.model);
  await saveConfigurationForm();
  await makeDefaultPair(LOCAL_CONFIGURATION);
}

async function chooseConfigurationModel(model: string): Promise<void> {
  await browser.waitUntil(
    async () =>
      await browser.execute((wanted: string) => {
        const select = document.querySelector(
          '[data-testid="llm-config-model"]'
        ) as HTMLSelectElement | null;
        if (!select || !Array.from(select.options).some((o) => o.value === wanted)) return false;
        select.value = wanted;
        select.dispatchEvent(new Event('change', { bubbles: true }));
        return select.value === wanted;
      }, model),
    {
      timeout: 20_000,
      interval: 500,
      timeoutMsg: `the configuration form never offered the model ${model}`,
    }
  );
}

function configurationRow(kind: string): string {
  return `[data-kind="${kind}"]`;
}

async function openRowForm(kind: string, action: string): Promise<void> {
  const row = await $(configurationRow(kind));
  await (await row.$(`[data-testid="${action}"]`)).click();
  await $('[data-testid="llm-configuration-form"]').waitForExist({
    timeout: 15_000,
    timeoutMsg: `the form of ${kind} never opened after ${action}`,
  });
}

async function typeInto(testId: string, value: string): Promise<void> {
  await browser.waitUntil(
    async () => {
      const input = await $(`[data-testid="${testId}"]`);
      if (!(await input.isExisting())) return false;
      if ((await input.getValue()) !== value) await input.setValue(value);
      return (await input.getValue()) === value;
    },
    { timeout: 20_000, interval: 500, timeoutMsg: `${testId} never held the typed value` }
  );
}

async function saveConfigurationForm(): Promise<void> {
  const save = '[data-testid="llm-config-save"]';
  await browser.waitUntil(async () => await $(save).isEnabled(), {
    timeout: 10_000,
    timeoutMsg: 'the save button of the configuration form never enabled',
  });
  await (await $(save)).click();
  await browser.waitUntil(
    async () =>
      !(await $('[data-testid="llm-configuration-form"]').isExisting()) ||
      (await $('[data-testid="llm-config-error"]').isExisting()),
    { timeout: 60_000, timeoutMsg: 'the configuration form never closed after save' }
  );
  if (await $('[data-testid="llm-config-error"]').isExisting()) {
    throw new Error(
      `saving the configuration failed: ${await (await $('[data-testid="llm-config-error"]')).getText()}`
    );
  }
}

async function makeDefaultPair(configurationName: string): Promise<void> {
  await $('[data-testid="llm-default-model"]').waitForExist({
    timeout: 20_000,
    timeoutMsg: 'the default pair section never listed a model',
  });
  await browser.waitUntil(
    async () =>
      await browser.execute((suffix: string) => {
        const select = document.querySelector(
          '[data-testid="llm-default-model"]'
        ) as HTMLSelectElement | null;
        const option = Array.from(select?.options ?? []).find((o) =>
          (o.textContent ?? '').trim().endsWith(suffix)
        );
        if (!select || !option) return false;
        select.value = option.value;
        select.dispatchEvent(new Event('change', { bubbles: true }));
        return true;
      }, ` · ${configurationName}`),
    {
      timeout: 20_000,
      interval: 500,
      timeoutMsg: `no model of the configuration ${configurationName} in the default pair list`,
    }
  );
  await $('[data-testid="llm-default-saved"]').waitForExist({
    timeout: 20_000,
    timeoutMsg: 'the default pair was never saved',
  });
}

export async function composerModelLabel(): Promise<string> {
  const badge = await $('[data-testid="composer-model-badge"]');
  const text = await badge.getText();
  const configuration = await badge.$('[data-testid="composer-model-configuration"]');
  const suffix = (await configuration.isExisting()) ? await configuration.getText() : '';
  return (suffix ? text.replace(suffix, '') : text).trim();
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

export async function pickComposerPair(configurationId: string, model: string): Promise<void> {
  const pair = `[data-testid="model-selector-pair-${configurationId}-${model}"]`;
  await browser.waitUntil(
    async () => {
      if (await $(pair).isExisting()) return true;
      if (!(await $('[data-testid="model-selector-search"]').isExisting())) {
        await (await $('[data-testid="composer-model-badge"]')).click();
      }
      return await $(pair).isExisting();
    },
    {
      timeout: 30_000,
      interval: 1_000,
      timeoutMsg: `the composer selector never listed ${model} of the configuration ${configurationId}`,
    }
  );
  await (await $(pair)).click();
}

export async function waitForComposerModel(model: string): Promise<void> {
  await browser.waitUntil(async () => (await composerModelLabel()) === model, {
    timeout: 30_000,
    timeoutMsg: `composer-model-badge never settled on ${model}`,
  });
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
  if (chosen) await (await $('[data-testid="project-filter"]')).selectByAttribute('value', chosen);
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

async function readUsd(selector: string): Promise<number | null> {
  const el = await $(selector);
  if (!(await el.isExisting())) return null;
  const match = (await el.getText()).trim().match(/\$([0-9]+(?:\.[0-9]+)?)/);
  return match ? parseFloat(match[1]) : null;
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
