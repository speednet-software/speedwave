import { makeDefaultProject, defaultProjectSlug } from '../helpers/projects';
import { applyPendingChangesAndWait, RESTART_WAIT_MS } from '../helpers/shell';
import {
  configureLocalProvider,
  lastAssistantText,
  openChat,
  openLlmSettings,
  pickComposerPair,
  requireLocalLlm,
  sendMessageAndWait,
  startNewConversation,
} from '../helpers/llm';
import { activeTabId } from '../helpers/spawn-args';
import { invokeOr } from '../helpers/tauri-invoke';
import { localModelUnavailable } from '../helpers/preflight';

const E2E_PROJECT_NAME = 'e2e-test';
const LOCAL_CONFIGURATION = 'e2e local server';

describe('LLM configurations', function () {
  before(async function () {
    this.timeout(180_000);
    if ((await defaultProjectSlug()) !== E2E_PROJECT_NAME) {
      await makeDefaultProject(E2E_PROJECT_NAME);
    }
    if (localModelUnavailable()) this.skip();
  });

  after(async function () {
    this.timeout(RESTART_WAIT_MS + 60_000);
    await openLlmSettings();
    const row = await $('[data-kind="local"]');
    if (await row.isExisting()) {
      await (await row.$('[data-testid="llm-action-remove"]')).click();
      await (await row.$('[data-testid="llm-action-remove-confirm"]')).click();
      await browser.waitUntil(async () => !(await $('[data-kind="local"]').isExisting()), {
        timeout: 15_000,
        timeoutMsg: 'the local configuration is still listed after remove',
      });
      await applyPendingChangesAndWait();
    }
  });

  it('adds a local server configuration and lists it with the harness it works with', async function () {
    this.timeout(120_000);
    const local = requireLocalLlm();
    await openLlmSettings();
    await configureLocalProvider(local.baseUrl, local.apiKey);

    const row = await $('[data-kind="local"]');
    await row.waitForExist({ timeout: 15_000 });
    expect(await (await row.$('[data-testid="llm-config-title"]')).getText()).toBe(
      LOCAL_CONFIGURATION
    );
    expect(await (await row.$('[data-testid="llm-config-works-with"]')).getText()).toContain(
      'Claude Code'
    );
  });

  it('starts a new tab on the default pair and shows the configuration next to the model', async function () {
    this.timeout(RESTART_WAIT_MS + 60_000);
    await applyPendingChangesAndWait();
    await openChat();
    await startNewConversation();

    const badge = await $('[data-testid="composer-model-configuration"]');
    await badge.waitForExist({
      timeout: 60_000,
      timeoutMsg: 'the configuration name never showed',
    });
    expect(await badge.getText()).toContain(LOCAL_CONFIGURATION);

    const project = await defaultProjectSlug();
    const pair = await invokeOr<{ harness: string; configuration_id: string } | null>(
      null,
      'get_chat_pair',
      { project, tabId: await activeTabId() }
    );
    expect(pair?.harness).toBe('claude-code');
  });

  it('moves the tab to another configuration picked in the composer', async function () {
    this.timeout(RESTART_WAIT_MS + 60_000);
    await pickComposerPair('anthropic');

    const project = await defaultProjectSlug();
    await browser.waitUntil(
      async () => {
        const pair = await invokeOr<{ configuration_id: string } | null>(null, 'get_chat_pair', {
          project,
          tabId: await activeTabId(),
        });
        return pair?.configuration_id === 'anthropic';
      },
      { timeout: 60_000, timeoutMsg: 'the tab never moved to the Anthropic configuration' }
    );
  });

  it('converses on the chosen pair', async function () {
    this.timeout(240_000);
    await sendMessageAndWait('Reply with the single word: ok.');

    expect((await lastAssistantText()).trim().length).toBeGreaterThan(0);
    expect(await (await $('[data-testid="composer-model-configuration"]')).getText()).toContain(
      LOCAL_CONFIGURATION
    );
  });

  it('hides the harness button while the experimental harnesses flag is off', async function () {
    this.timeout(30_000);
    await openChat();

    expect(await $('[data-testid="composer-harness-badge"]').isExisting()).toBe(false);
  });
});
