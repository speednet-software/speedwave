import { makeDefaultProject, defaultProjectSlug, openTabIn } from '../helpers/projects';
import {
  applyPendingChangesAndWait,
  FLAKY_STEP_RETRIES,
  RESTART_WAIT_MS,
  servicesWaitingForRestart,
} from '../helpers/shell';
import { waitForHealthy } from '../helpers/health';
import { restartAppAndReconnect } from '../helpers/app-restart';
import { chatSpawn, waitForReadySession } from '../helpers/spawn-args';
import { pickComposerEffort } from '../helpers/applied-effort';
import { clearModelPinFile, clearEffortPinFile, readModelPin } from '../helpers/host-files';
import {
  anthropicCatalog,
  latestAnthropicModelIds,
  catalogEntryForBadgeLabel,
  modelPickerRowIds,
  defaultModelPickerRowId,
  ONE_MILLION_MARKER,
  type AnthropicCatalogEntry,
} from '../helpers/anthropic-catalog';
import {
  openLlmSettings,
  openChat,
  configureLocalProvider,
  configureOpenRouter,
  composerModelLabel,
  configureAnthropicApiKey,
  removeAnthropicApiKey,
  removeConfiguration,
  requireAnthropicKey,
  pickComposerModel,
  sendMessageAndWait,
  startNewConversation,
  resumeNewestConversation,
  waitForConversationLoaded,
  assistantMessageCount,
  requireLocalLlm,
  requireOpenrouterKey,
  requireOpenrouterModel,
  waitForComposerModel,
  lastAssistantText,
  queueMessageViaEnter,
  waitForTurnStart,
  waitForTurnComplete,
  sendMessageNoWait,
  openHistory,
} from '../helpers/llm';
import { localLlmUnreachable } from '../helpers/preflight';
import { invokeOr } from '../helpers/tauri-invoke';

const E2E_PROJECT_NAME = 'e2e-test';
const ANTHROPIC_PROJECT = 'e2e-second';
const HAIKU_MODEL = 'claude-haiku-5-5';
const SONNET_MODEL = 'claude-sonnet-5-5';
const ALL_EFFORT_LEVELS = ['low', 'medium', 'high', 'xhigh', 'max'];
const RENAMED_TITLE = 'E2E renamed tab';

async function readActiveTab(
  read: (tab: ChainablePromiseElement) => Promise<string>
): Promise<string> {
  const tab = await $('[data-testid="chat-tab"][data-active="true"]');
  if (!(await tab.isExisting())) return '';
  return (await read(tab)).trim();
}

async function activeTabTitle(): Promise<string> {
  return readActiveTab(async (tab) => (await tab.$('[data-testid="chat-tab-title"]')).getText());
}

async function activeTabFullTitle(): Promise<string> {
  return readActiveTab(async (tab) => (await tab.getAttribute('data-title')) ?? '');
}

async function waitForActiveTabTitle(
  accept: (title: string) => boolean,
  what: string
): Promise<string> {
  let seen = '';
  try {
    await browser.waitUntil(
      async () => {
        seen = await activeTabTitle();
        return accept(seen);
      },
      { timeout: 60_000, interval: 1_000 }
    );
  } catch (e) {
    throw new Error(`the active tab title stayed "${seen}" instead of ${what}: ${String(e)}`);
  }
  return seen;
}

async function activeHistoryRowLabel(): Promise<string> {
  await openHistory();
  const row = await $('[data-testid="conversations-sidebar-row"][data-active="true"]');
  await row.waitForExist({
    timeout: 15_000,
    timeoutMsg: 'the history listed no row for the active session',
  });
  const label = (await (await row.$('[data-testid="conversation-row-label"]')).getText()).trim();
  await (await $('[data-testid="conversations-sidebar-close"]')).click();
  return label;
}

function shownPrefix(tabTitle: string): string {
  return tabTitle.replace(/…$/, '');
}

async function openSlashPopover(): Promise<void> {
  const input = await $('[data-testid="chat-input"]');
  await input.waitForExist({ timeout: 15_000 });
  await input.setValue('/');
  await $('[data-testid="slash-menu"]').waitForExist({ timeout: 15_000 });
  await browser.waitUntil(
    async () => !(await $('[data-testid="slash-popover-loading"]').isExisting()),
    { timeout: 15_000, timeoutMsg: 'slash-popover-loading never cleared' }
  );
}

async function clearComposer(): Promise<void> {
  await browser.execute(() => {
    const ta = document.querySelector('[data-testid="chat-input"]') as HTMLTextAreaElement | null;
    if (!ta) return;
    ta.value = '';
    ta.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

async function openModelSelector(): Promise<void> {
  await waitForReadySession();
  await browser.waitUntil(
    async () => {
      try {
        if (await $('[data-testid="model-selector-search"]').isExisting()) return true;
        const badge = await $('[data-testid="composer-model-badge"]');
        if (!(await badge.isEnabled())) return false;
        await badge.click();
        await $('[data-testid="model-selector-search"]').waitForExist({ timeout: 2_000 });
        return true;
      } catch {
        return false;
      }
    },
    {
      timeout: 90_000,
      timeoutMsg:
        'composer-model-badge never opened the picker, the session never reported its models',
    }
  );
}

async function pickModelOption(catalogId: string): Promise<void> {
  const search = await $('[data-testid="model-selector-search"]');
  await search.waitForExist({ timeout: 5_000 });
  await search.setValue(catalogId);
  const option = await $(`[data-testid="model-selector-option-${catalogId}"]`);
  await option.waitForExist({ timeout: 10_000, timeoutMsg: `option ${catalogId} never appeared` });
  await option.click();
}

async function listedModelIds(): Promise<string[]> {
  await browser.waitUntil(
    async () => (await $$('[data-testid^="model-selector-option-"]').getElements()).length > 1,
    { timeout: 30_000, timeoutMsg: 'model selector never listed more than one option' }
  );
  const ids: string[] = [];
  for (const opt of await $$('[data-testid^="model-selector-option-"]').getElements()) {
    const testid = (await opt.getAttribute('data-testid')) ?? '';
    ids.push(testid.replace('model-selector-option-', ''));
  }
  return ids;
}

async function defaultModel(): Promise<string | null> {
  const pair = await invokeOr<{ model: string | null } | null>(null, 'get_default_llm_pair', {
    project: await defaultProjectSlug(),
  });
  return pair?.model ?? null;
}

function modelPinIs(id: string): boolean {
  return (readModelPin(ANTHROPIC_PROJECT) ?? '').replace(ONE_MILLION_MARKER, '') === id;
}

function requireCatalogEntry(catalog: AnthropicCatalogEntry[], id: string): AnthropicCatalogEntry {
  const entry = catalog.find((m) => m.id === id);
  if (!entry) {
    throw new Error(
      `the Anthropic catalog does not list ${id}; listed: ${catalog.map((m) => m.id).join(', ')}`
    );
  }
  return entry;
}

async function selectModel(id: string): Promise<void> {
  await openModelSelector();
  await pickModelOption(id);
}

async function waitForModelPickerRows(project: string): Promise<string[]> {
  let ids: string[] = [];
  await browser.waitUntil(
    async () => {
      ids = (await modelPickerRowIds(project)) ?? [];
      return ids.length > 0;
    },
    {
      timeout: 90_000,
      timeoutMsg: `the session of ${project} never reported its model list (list_model_picker stayed empty)`,
    }
  );
  return ids;
}

async function waitForDefaultPickerRow(project: string): Promise<string> {
  let id: string | null = null;
  await browser.waitUntil(
    async () => {
      id = await defaultModelPickerRowId(project);
      return id !== null;
    },
    {
      timeout: 90_000,
      timeoutMsg: `the session of ${project} never reported a default row (list_model_picker)`,
    }
  );
  if (id === null) throw new Error(`no default row for ${project}`);
  return id;
}

async function waitForCatalogBadge(
  catalog: AnthropicCatalogEntry[]
): Promise<AnthropicCatalogEntry> {
  let label = '';
  let entry: AnthropicCatalogEntry | null = null;
  try {
    await browser.waitUntil(
      async () => {
        label = await composerModelLabel();
        entry = catalogEntryForBadgeLabel(catalog, label);
        return entry !== null;
      },
      { timeout: 30_000 }
    );
  } catch (e) {
    throw new Error(
      `composer-model-badge never showed a catalog family, last label "${label}": ${String(e)}`
    );
  }
  expect(label).not.toMatch(ONE_MILLION_MARKER);
  if (!entry) throw new Error(`composer-model-badge showed an unrecognized label "${label}"`);
  return entry;
}

async function waitForBadgeFamily(entry: AnthropicCatalogEntry): Promise<void> {
  await browser.waitUntil(async () => (await composerModelLabel()) === entry.family, {
    timeout: 30_000,
    timeoutMsg: `composer-model-badge never settled on ${entry.family}`,
  });
}

describe('Slash Popover + Model/Effort Selector', function () {
  before(async function () {
    this.timeout(180_000);
    if ((await defaultProjectSlug()) !== E2E_PROJECT_NAME) {
      await makeDefaultProject(E2E_PROJECT_NAME);
    }
    expect(await defaultProjectSlug()).toBe(E2E_PROJECT_NAME);
    await openChat();
  });

  afterEach(async function () {
    if (await $('[data-testid="slash-menu"]').isExisting()) {
      await browser.keys('Escape');
    }
    if (await $('[data-testid="model-selector-search"]').isExisting()) {
      await browser.keys('Escape');
    }
    await clearComposer();
  });

  it('shows the allowlisted popover, past its loader, hiding non-allowlisted natives', async function () {
    this.timeout(60_000);
    await openSlashPopover();

    expect(await $('[data-testid="slash-popover-unavailable"]').isExisting()).toBe(false);

    const items = await $$('[data-testid="slash-menu-item"]').getElements();
    for (const item of items) {
      expect((await item.getText()).trim()).not.toMatch(/^config\b/);
    }

    await browser.waitUntil(
      async () => (await $$('[data-testid="slash-menu-item"]').getElements()).length > 0,
      { timeout: 15_000, timeoutMsg: 'slash popover listed zero commands' }
    );
    await browser.keys('Escape');
  });

  it('switches the model mid-session without restarting, renders a control chip, and survives resume', async function () {
    this.timeout(240_000);
    await startNewConversation();
    await sendMessageAndWait('Say hello in one word.');
    const beforeCount = await assistantMessageCount();

    await openModelSelector();
    await browser.waitUntil(
      async () => (await $$('[data-testid^="model-selector-option-"]').getElements()).length > 1,
      { timeout: 30_000, timeoutMsg: 'model selector never listed more than one option' }
    );
    const options = await $$('[data-testid^="model-selector-option-"]').getElements();
    const currentBadge = await composerModelLabel();
    let targetId: string | null = null;
    for (const opt of options) {
      const testid = await opt.getAttribute('data-testid');
      const id = (testid ?? '').replace('model-selector-option-', '');
      if (id && !currentBadge.includes(id)) {
        targetId = id;
        break;
      }
    }
    if (!targetId) throw new Error('no alternative selectable model found in the selector');
    console.log(`[20-slash-and-model-selector] switching to model-selector option: ${targetId}`);
    await pickModelOption(targetId);

    expect(await servicesWaitingForRestart()).toEqual([]);
    expect(await defaultModel()).toBe(requireOpenrouterModel());
    await waitForHealthy(E2E_PROJECT_NAME);

    await $('[data-testid="control-chip"][data-command="model"]').waitForExist({
      timeout: 30_000,
      timeoutMsg: `model control-chip never rendered after switching to ${targetId}`,
    });

    await pickComposerModel(requireOpenrouterModel());
    await sendMessageAndWait('Say goodbye in one word.');
    expect(await assistantMessageCount()).toBeGreaterThan(beforeCount);
    await browser.waitUntil(async () => (await composerModelLabel()) === requireOpenrouterModel(), {
      timeout: 30_000,
      timeoutMsg: 'composer-model-badge never settled on the cheap model after the reply',
    });

    await startNewConversation();
    await resumeNewestConversation();
    await waitForConversationLoaded(2);
    expect(await $('[data-testid="control-chip"][data-command="model"]').isExisting()).toBe(true);
  });

  it('a routed model picked in an empty tab starts that tab on it and leaves the default pair alone', async function () {
    this.timeout(180_000);
    await startNewConversation();
    const mark = await waitForReadySession();
    await openModelSelector();
    const id = (await listedModelIds()).find((listed) => listed !== requireOpenrouterModel());
    if (!id) throw new Error('the model selector listed no second OpenRouter model');
    await pickModelOption(id);

    await waitForReadySession(mark);
    await waitForComposerModel(id);
    expect(await defaultModel()).toBe(requireOpenrouterModel());
    expect(await servicesWaitingForRestart()).toEqual([]);

    await pickComposerModel(requireOpenrouterModel());
    await waitForComposerModel(requireOpenrouterModel());
  });

  it('a new chat follows the default pair to a local server and back', async function () {
    this.timeout(2 * RESTART_WAIT_MS + 120_000);
    if (localLlmUnreachable()) this.skip();
    const local = requireLocalLlm();
    await openLlmSettings();
    await configureLocalProvider(local);
    await applyPendingChangesAndWait();
    await openChat();
    await openTabIn(E2E_PROJECT_NAME);
    await waitForComposerModel(local.model);

    await openLlmSettings();
    await configureOpenRouter(requireOpenrouterKey());
    expect(await removeConfiguration('local')).toBe(true);
    await applyPendingChangesAndWait();
    await openChat();
  });

  it('OpenRouter: a provider save leaves a routable model before the first message', async function () {
    this.retries(FLAKY_STEP_RETRIES);
    this.timeout(2 * RESTART_WAIT_MS + 60_000);
    await openLlmSettings();
    await configureOpenRouter(requireOpenrouterKey());
    const applyBtn = await $('[data-testid="pending-changes-apply"]');
    const restartRequested = await applyBtn.waitForExist({ timeout: 10_000 }).then(
      () => true,
      () => false
    );
    if (restartRequested) await applyPendingChangesAndWait();
    await openChat();
    await startNewConversation();

    await waitForComposerModel(requireOpenrouterModel());
  });

  it('OpenRouter: an effort pick reaches the live session, which keeps answering', async function () {
    this.timeout(180_000);
    try {
      await sendMessageAndWait('Reply with the single word: ok.');
      await pickComposerEffort('low');
      expect(await $('[data-testid="effort-deferred-notice"]').isExisting()).toBe(false);
      expect(await $('[data-testid="control-chip"][data-command="effort"]').isExisting()).toBe(
        false
      );

      await sendMessageAndWait('Reply with the single word: yes.');
      expect((await lastAssistantText()).toLowerCase()).toContain('yes');
    } finally {
      clearEffortPinFile(E2E_PROJECT_NAME);
    }
  });

  describe('Anthropic model + effort persistence', function () {
    before(async function () {
      this.timeout(600_000);
      if ((await defaultProjectSlug()) !== ANTHROPIC_PROJECT) {
        await makeDefaultProject(ANTHROPIC_PROJECT);
      }
      await configureAnthropicApiKey(requireAnthropicKey());
    });

    after(async function () {
      this.timeout(600_000);
      try {
        clearModelPinFile(ANTHROPIC_PROJECT);
      } finally {
        try {
          clearEffortPinFile(ANTHROPIC_PROJECT);
        } finally {
          await removeAnthropicApiKey();
        }
      }
    });

    it('(a) a fresh, unpinned session spawns with --model default, no --effort, and reports the account default in SystemInit', async function () {
      this.timeout(180_000);
      const mark = await chatSpawn();
      await openChat();
      const freshArgs = (await waitForReadySession(mark)).args;

      expect(freshArgs.filter((a) => a === '--model').length).toBe(1);
      expect(freshArgs[freshArgs.indexOf('--model') + 1]).toBe('default');
      expect(freshArgs).not.toContain('--effort');

      const catalog = await anthropicCatalog();
      const latestIds = await latestAnthropicModelIds();
      const pickerIds = await waitForModelPickerRows(ANTHROPIC_PROJECT);
      const entry = await waitForCatalogBadge(catalog);
      expect(latestIds).toContain(entry.id);

      const haiku = requireCatalogEntry(catalog, HAIKU_MODEL);
      requireCatalogEntry(catalog, SONNET_MODEL);
      expect(pickerIds).toContain(HAIKU_MODEL);
      expect(pickerIds).toContain(SONNET_MODEL);

      await selectModel(HAIKU_MODEL);
      await waitForBadgeFamily(haiku);
      await sendMessageAndWait('Say hi in one word.');
    });

    it('(a2) the picker lists one clean row per model, marks the active one and badges the plan default', async function () {
      this.timeout(120_000);
      await openModelSelector();
      const ids = await listedModelIds();

      expect(new Set(ids).size).toBe(ids.length);
      for (const id of ids) {
        expect(id).not.toMatch(ONE_MILLION_MARKER);
      }
      for (const opt of await $$('[data-testid^="model-selector-option-"]').getElements()) {
        expect(await opt.getText()).not.toMatch(ONE_MILLION_MARKER);
      }
      expect((await $$('[data-testid="model-selector-default-badge"]').getElements()).length).toBe(
        1
      );
      expect((await $$('[data-testid="model-selector-active-mark"]').getElements()).length).toBe(1);
      expect(ids).toEqual(await modelPickerRowIds(ANTHROPIC_PROJECT));
      await browser.keys('Escape');
    });

    it('(b) a composer pick is tab-scoped and writes the settings.json pin: it wires the switch, rides the tab respawn as --model, and sets the project default for new tabs', async function () {
      this.timeout(360_000);
      const catalog = await anthropicCatalog();
      const haiku = requireCatalogEntry(catalog, HAIKU_MODEL);

      await selectModel(SONNET_MODEL);
      await browser.waitUntil(async () => modelPinIs(SONNET_MODEL), {
        timeout: 10_000,
        timeoutMsg: 'the Sonnet pick never wrote the settings.json model pin',
      });

      await selectModel(HAIKU_MODEL);
      await $('[data-testid="control-chip"][data-command="model"]').waitForExist({
        timeout: 30_000,
        timeoutMsg: `model control-chip never rendered after picking ${HAIKU_MODEL}`,
      });
      expect(
        await (await $('[data-testid="control-chip"][data-command="model"]')).getText()
      ).not.toMatch(ONE_MILLION_MARKER);
      await browser.waitUntil(async () => modelPinIs(HAIKU_MODEL), {
        timeout: 10_000,
        timeoutMsg: 'the Haiku pick never replaced the settings.json model pin',
      });
      await waitForBadgeFamily(haiku);

      await sendMessageAndWait('Say hi in one word.');
      await waitForBadgeFamily(haiku);

      const mark = await waitForReadySession();
      await pickComposerEffort('max');
      expect(await $('[data-testid="effort-deferred-notice"]').isExisting()).toBe(false);
      expect(await $('[data-testid="control-chip"][data-command="effort"]').isExisting()).toBe(
        false
      );
      await sendMessageAndWait('Say hi in one word, at the new effort.');
      const afterEffortPick = await chatSpawn();
      expect(afterEffortPick?.boot).toBe(mark.boot);
      expect(afterEffortPick?.seq).toBe(mark.seq);

      await startNewConversation();
      const newConversationArgs = (await waitForReadySession(mark)).args;
      expect(newConversationArgs.filter((a) => a === '--effort').length).toBe(1);
      expect(newConversationArgs[newConversationArgs.indexOf('--effort') + 1]).toBe('max');
      expect(newConversationArgs.filter((a) => a === '--model').length).toBe(1);
      const launchedModel = newConversationArgs[newConversationArgs.indexOf('--model') + 1];
      expect(launchedModel.replace(ONE_MILLION_MARKER, '')).toContain(HAIKU_MODEL);
      expect(modelPinIs(HAIKU_MODEL)).toBe(true);
    });

    it('(c) a restart spawns with the tab model (carried by the settings.json pin); the effort pin survives too', async function () {
      this.timeout(360_000);
      const pinBeforeRestart = readModelPin(ANTHROPIC_PROJECT);
      expect(modelPinIs(HAIKU_MODEL)).toBe(true);
      const mark = await chatSpawn();
      await restartAppAndReconnect();

      if ((await defaultProjectSlug()) !== ANTHROPIC_PROJECT) {
        await makeDefaultProject(ANTHROPIC_PROJECT);
      }
      await openChat();

      expect((await (await $('[data-testid="effort-segment"]')).getText()).trim()).toBe('Max');

      const freshArgs = (await waitForReadySession(mark)).args;
      expect(freshArgs.filter((a) => a === '--model').length).toBe(1);
      expect(freshArgs[freshArgs.indexOf('--model') + 1]).toBe(pinBeforeRestart);
      expect(freshArgs.filter((a) => a === '--effort').length).toBe(1);
      expect(freshArgs[freshArgs.indexOf('--effort') + 1]).toBe('max');

      await sendMessageAndWait('Say hi in one word, again.');
      expect(
        (await $$('[data-testid="control-chip"][data-command="model"]').getElements()).length
      ).toBe(0);
    });

    it('(c2) with chat tabs, a pick on an idle tab respawns it and sets the project default for the next new tab, and the Default row clears it', async function () {
      this.timeout(420_000);
      await restartAppAndReconnect();

      try {
        if ((await defaultProjectSlug()) !== ANTHROPIC_PROJECT) {
          await makeDefaultProject(ANTHROPIC_PROJECT);
        }
        await openChat();
        await $('[data-testid="chat-tabs"]').waitForExist({
          timeout: 30_000,
          timeoutMsg: 'chat tab bar never appeared',
        });

        await waitForReadySession();
        await startNewConversation();
        const beforePick = await waitForReadySession();
        await selectModel(SONNET_MODEL);
        const afterPick = await waitForReadySession(beforePick);
        const priorArgs = afterPick.args;
        expect(priorArgs[priorArgs.indexOf('--model') + 1]).toBe(SONNET_MODEL);
        await browser.waitUntil(async () => modelPinIs(SONNET_MODEL), {
          timeout: 10_000,
          timeoutMsg: 'the Sonnet pick never wrote the settings.json model pin',
        });

        const newTabBtn = await $('[data-testid="chat-tabs-new"]');
        await browser.waitUntil(async () => await newTabBtn.isEnabled(), {
          timeout: 10_000,
          timeoutMsg: 'chat-tabs-new never became enabled',
        });
        await newTabBtn.click();
        const newTab = await waitForReadySession(afterPick);
        const newTabArgs = newTab.args;
        expect(newTabArgs.filter((a) => a === '--model').length).toBe(1);
        expect(newTabArgs[newTabArgs.indexOf('--model') + 1]).toBe(SONNET_MODEL);

        const defaultRowId = await waitForDefaultPickerRow(ANTHROPIC_PROJECT);
        await openModelSelector();
        await pickModelOption(defaultRowId);
        const afterDefault = await waitForReadySession(newTab);
        const priorArgsAfterDefault = afterDefault.args;
        expect(priorArgsAfterDefault[priorArgsAfterDefault.indexOf('--model') + 1]).toBe('default');

        await browser.waitUntil(async () => readModelPin(ANTHROPIC_PROJECT) === null, {
          timeout: 10_000,
          timeoutMsg: 'picking the Default row never cleared the settings.json model key',
        });

        const secondNewTabBtn = await $('[data-testid="chat-tabs-new"]');
        await browser.waitUntil(async () => await secondNewTabBtn.isEnabled(), {
          timeout: 10_000,
          timeoutMsg: 'chat-tabs-new never became enabled',
        });
        await secondNewTabBtn.click();
        const thirdTab = await waitForReadySession(afterDefault);
        const thirdTabArgs = thirdTab.args;
        expect(thirdTabArgs.filter((a) => a === '--model').length).toBe(1);
        expect(thirdTabArgs[thirdTabArgs.indexOf('--model') + 1]).toBe('default');

        const haiku = requireCatalogEntry(await anthropicCatalog(), HAIKU_MODEL);
        await selectModel(HAIKU_MODEL);
        await waitForReadySession(thirdTab);
        await waitForBadgeFamily(haiku);
        const prompt = 'Say hi in one word, so this tab gets a title.';
        await sendMessageAndWait(prompt);
        await waitForActiveTabTitle(
          (title) => title !== '' && title !== 'New chat' && !prompt.startsWith(shownPrefix(title)),
          'the title Claude Code generated'
        );
        expect(await activeHistoryRowLabel()).toBe(await activeTabFullTitle());

        await sendMessageNoWait(`/rename ${RENAMED_TITLE}`);
        await waitForActiveTabTitle((title) => title === RENAMED_TITLE, `"${RENAMED_TITLE}"`);
        expect(await activeHistoryRowLabel()).toBe(RENAMED_TITLE);
      } finally {
        await restartAppAndReconnect();
        if ((await defaultProjectSlug()) !== ANTHROPIC_PROJECT) {
          await makeDefaultProject(ANTHROPIC_PROJECT);
        }
        await openChat();
      }
    });

    it('(d) a model pick made mid-stream is queued and applied only after the turn ends', async function () {
      this.timeout(240_000);
      const haiku = requireCatalogEntry(await anthropicCatalog(), HAIKU_MODEL);

      await selectModel(HAIKU_MODEL);
      await waitForBadgeFamily(haiku);

      await openModelSelector();
      await queueMessageViaEnter('Count slowly from one to five, one number per line.');
      await waitForTurnStart();

      await pickModelOption(SONNET_MODEL);
      expect(await $('[data-testid="model-selector-search"]').isExisting()).toBe(false);
      expect(await $('[data-testid="control-chip"][data-command="model"]').isExisting()).toBe(
        false
      );

      await waitForTurnComplete();
      await $('[data-testid="control-chip"][data-command="model"]').waitForExist({
        timeout: 30_000,
        timeoutMsg: `queued model pick (${SONNET_MODEL}) never flushed after the turn ended`,
      });
    });

    it('(e) the effort slider matches the active model', async function () {
      this.timeout(120_000);
      const catalog = await anthropicCatalog();
      const currentBadge = (await composerModelLabel()).trim();
      const currentEntry = catalogEntryForBadgeLabel(catalog, currentBadge);
      if (!currentEntry || currentEntry.effort_levels.length === 0) {
        throw new Error(`active model "${currentBadge}" unexpectedly has no effort levels`);
      }

      await (await $('[data-testid="effort-segment"]')).click();
      await $('[data-testid="effort-popover"]').waitForExist({ timeout: 10_000 });

      for (const level of currentEntry.effort_levels) {
        expect(await $(`[data-testid="effort-stop-${level}"]`).isExisting()).toBe(true);
      }
      for (const level of ALL_EFFORT_LEVELS.filter(
        (l) => !currentEntry.effort_levels.includes(l)
      )) {
        expect(await $(`[data-testid="effort-stop-${level}"]`).isExisting()).toBe(false);
      }

      const popoverText = await (await $('[data-testid="effort-popover"]')).getText();
      expect(popoverText).not.toMatch(/(^|\s)\?(\s|$)/);
      await browser.keys('Escape');
      await $('[data-testid="effort-popover"]').waitForExist({ timeout: 10_000, reverse: true });

      await pickComposerEffort('low');
      await browser.waitUntil(
        async () => (await (await $('[data-testid="effort-segment"]')).getText()).trim() === 'Low',
        { timeout: 10_000, timeoutMsg: 'effort-segment never showed Low after the pick' }
      );
      expect(await $('[data-testid="control-chip"][data-command="effort"]').isExisting()).toBe(
        false
      );

      await (await $('[data-testid="effort-segment"]')).click();
      await $('[data-testid="effort-popover-header"]').waitForExist({ timeout: 10_000 });
      expect((await (await $('[data-testid="effort-popover-header"]')).getText()).trim()).toBe(
        'Effort Low'
      );
      await browser.keys('Escape');
    });
  });
});
