import { makeDefaultProject, defaultProjectSlug } from '../helpers/projects';
import { applyPendingChangesAndWait, RESTART_WAIT_MS } from '../helpers/shell';
import {
  configurationOfKind,
  configureLocalProvider,
  lastAssistantText,
  openChat,
  openLlmSettings,
  pickComposerPair,
  removeConfiguration,
  requireLocalLlm,
  sendMessageAndWait,
  startNewConversation,
  type StoredConfiguration,
} from '../helpers/llm';
import { activeTabId, chatSpawn, waitForReadySession } from '../helpers/spawn-args';
import { invokeOr } from '../helpers/tauri-invoke';
import { localLlmUnreachable } from '../helpers/preflight';

const E2E_PROJECT_NAME = 'e2e-test';
const LOCAL_CONFIGURATION = 'e2e local server';

interface TabPair {
  harness: string;
  model: string | null;
  configuration_id: string;
  pinned: boolean;
}

async function tabPair(): Promise<TabPair | null> {
  return invokeOr<TabPair | null>(null, 'get_chat_pair', {
    project: await defaultProjectSlug(),
    tabId: await activeTabId(),
  });
}

async function defaultConfigurationId(): Promise<string | null> {
  const pair = await invokeOr<{ configuration_id: string } | null>(null, 'get_default_llm_pair', {
    project: await defaultProjectSlug(),
  });
  return pair?.configuration_id ?? null;
}

async function openRouterWithModel(): Promise<StoredConfiguration & { model: string }> {
  const configuration = await configurationOfKind('open_router');
  const model = configuration?.model ?? null;
  if (configuration === null || model === null) {
    throw new Error('the project has no OpenRouter configuration with a stored model');
  }
  return { ...configuration, model };
}

async function composerConfigurationName(): Promise<string> {
  const name = await $('[data-testid="composer-model-configuration"]');
  return (await name.isExisting()) ? await name.getText() : '';
}

describe('LLM configurations', function () {
  before(async function () {
    this.timeout(180_000);
    if ((await defaultProjectSlug()) !== E2E_PROJECT_NAME) {
      await makeDefaultProject(E2E_PROJECT_NAME);
    }
    if (localLlmUnreachable()) this.skip();
    await openRouterWithModel();
    expect(await configurationOfKind('local')).toBeNull();
  });

  after(async function () {
    this.timeout(RESTART_WAIT_MS + 120_000);
    await openLlmSettings();
    if (await removeConfiguration('local')) {
      const applyBtn = await $('[data-testid="pending-changes-apply"]');
      const restartRequested = await applyBtn.waitForExist({ timeout: 10_000 }).then(
        () => true,
        () => false
      );
      if (restartRequested) await applyPendingChangesAndWait();
    }
  });

  it('adds a local server configuration and lists it with its status and the harness it works with', async function () {
    this.timeout(120_000);
    const local = requireLocalLlm();
    await openLlmSettings();
    await configureLocalProvider(local.baseUrl, local.apiKey);

    const row = await $('[data-kind="local"]');
    await row.waitForExist({ timeout: 15_000 });
    expect(await (await row.$('[data-testid="llm-config-title"]')).getText()).toBe(
      LOCAL_CONFIGURATION
    );
    expect(await (await row.$('[data-testid="llm-config-status"]')).getText()).toBe('server ok');
    expect(await (await row.$('[data-testid="llm-config-works-with"]')).getText()).toContain(
      'Claude Code'
    );
  });

  it('starts a new chat on the default pair and shows its configuration next to the model', async function () {
    this.timeout(RESTART_WAIT_MS + 180_000);
    await applyPendingChangesAndWait();
    await openChat();
    await startNewConversation();

    await browser.waitUntil(async () => (await composerConfigurationName()) !== '', {
      timeout: 60_000,
      timeoutMsg: 'the configuration name never showed next to the model',
    });
    expect(await composerConfigurationName()).toContain(LOCAL_CONFIGURATION);
    const pair = await tabPair();
    expect(pair?.harness).toBe('claude-code');
    expect(pair?.configuration_id).toBe((await configurationOfKind('local'))?.id);
    expect(await $('[data-testid="composer-harness-badge"]').isExisting()).toBe(false);
  });

  it('moves the tab to a model of another configuration picked in the model list and leaves the default pair alone', async function () {
    this.timeout(2 * RESTART_WAIT_MS + 60_000);
    const openRouter = await openRouterWithModel();
    const local = await configurationOfKind('local');
    expect(await defaultConfigurationId()).toBe(local?.id);
    const mark = await chatSpawn(await activeTabId());

    await pickComposerPair(openRouter.id, openRouter.model);

    await browser.waitUntil(
      async () => {
        const pair = await tabPair();
        return pair?.pinned === true && pair.configuration_id === openRouter.id;
      },
      {
        timeout: RESTART_WAIT_MS,
        interval: 1_000,
        timeoutMsg: 'the tab never moved to the OpenRouter configuration',
      }
    );
    await waitForReadySession(mark, RESTART_WAIT_MS);
    expect((await tabPair())?.model).toBe(openRouter.model);
    expect(await defaultConfigurationId()).toBe(local?.id);
    await browser.waitUntil(
      async () => (await composerConfigurationName()).includes(openRouter.name),
      {
        timeout: 30_000,
        timeoutMsg: 'the model button never named the OpenRouter configuration',
      }
    );
  });

  it('converses on the picked pair', async function () {
    this.timeout(240_000);
    const openRouter = await openRouterWithModel();

    await sendMessageAndWait('Reply with the single word: ok.');

    expect((await lastAssistantText()).toLowerCase()).toContain('ok');
    expect((await tabPair())?.configuration_id).toBe(openRouter.id);
    expect(await composerConfigurationName()).toContain(openRouter.name);
    expect(await defaultConfigurationId()).toBe((await configurationOfKind('local'))?.id);
  });
});
