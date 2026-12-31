import { makeDefaultProject, defaultProjectSlug } from '../helpers/projects';
import { applyPendingChangesAndWait, RESTART_WAIT_MS } from '../helpers/shell';
import {
  openLlmSettings,
  openChat,
  openUsage,
  configureLocalProvider,
  configureOpenRouter,
  removeConfiguration,
  sendMessageAndWait,
  lastAssistantText,
  conversationText,
  waitForConversationLoaded,
  resumeNewestConversation,
  startNewConversation,
  requireLocalLlm,
  requireOpenrouterKey,
  requireOpenrouterModel,
  waitForComposerModel,
  configurationOfKind,
  staysUnpriced,
  modelRowsUnpriced,
} from '../helpers/llm';
import { MEMORY_ANSWER, MEMORY_RECALL_PROMPT } from '../helpers/memory-fact';
import { localModelUnavailable } from '../helpers/preflight';
import { pickComposerEffort } from '../helpers/applied-effort';
import { clearEffortPinFile } from '../helpers/host-files';

const E2E_PROJECT_NAME = 'e2e-test';

describe('Local Provider + Resume', function () {
  before(async function () {
    this.timeout(180_000);
    if ((await defaultProjectSlug()) !== E2E_PROJECT_NAME) {
      await makeDefaultProject(E2E_PROJECT_NAME);
    }
    expect(await defaultProjectSlug()).toBe(E2E_PROJECT_NAME);
    if (localModelUnavailable()) this.skip();
  });

  it('switches the provider to the local server (full restart)', async function () {
    this.timeout(RESTART_WAIT_MS + 60_000);
    const local = requireLocalLlm();
    await openLlmSettings();
    await configureLocalProvider(local);
    await applyPendingChangesAndWait();
    await openChat();
    await startNewConversation();
    await waitForComposerModel(local.model);
  });

  it('goes on with a conversation of the earlier provider on its own model after the default changed (a)', async function () {
    this.timeout(240_000);
    await openChat();
    await resumeNewestConversation();
    await waitForConversationLoaded(2);
    await waitForComposerModel(requireOpenrouterModel());
    expect(await conversationText()).toContain(MEMORY_ANSWER);

    await sendMessageAndWait(MEMORY_RECALL_PROMPT);
    expect(await lastAssistantText()).toContain(MEMORY_ANSWER);
  });

  it('recalls the fact by resuming from history (b)', async function () {
    this.timeout(240_000);
    await startNewConversation();
    await resumeNewestConversation();
    await waitForConversationLoaded(2);
    await sendMessageAndWait(`Again: ${MEMORY_RECALL_PROMPT}`);
    expect(await lastAssistantText()).toContain(MEMORY_ANSWER);
  });

  it('takes an effort pick on the live local-model session, which keeps answering', async function () {
    this.timeout(240_000);
    try {
      await openChat();
      await startNewConversation();
      await waitForComposerModel(requireLocalLlm().model);
      await sendMessageAndWait('Reply with the single word: ok.');
      await pickComposerEffort('max');
      expect(await $('[data-testid="effort-deferred-notice"]').isExisting()).toBe(false);
      expect(await $('[data-testid="control-chip"][data-command="effort"]').isExisting()).toBe(
        false
      );

      await sendMessageAndWait('Once more, reply with the single word: ok.');
      expect((await lastAssistantText()).toLowerCase()).toContain('ok');
    } finally {
      clearEffortPinFile(E2E_PROJECT_NAME);
    }
  });

  it('does not price a local model in the chat footer', async function () {
    this.timeout(240_000);
    await openChat();
    await startNewConversation();
    await sendMessageAndWait('Reply with the single word: ok.');
    expect(await staysUnpriced('[data-testid="session-stats"]')).toBe(true);
    expect(await $('[data-testid="meta-cost"]').isExisting()).toBe(false);
  });

  it('does not price the local model on the usage dashboard', async function () {
    this.timeout(30_000);
    await openUsage();
    expect(await modelRowsUnpriced(requireLocalLlm().model)).toBe(true);
  });

  it('switches back to OpenRouter (provider change works both ways)', async function () {
    this.timeout(2 * RESTART_WAIT_MS + 60_000);
    await openLlmSettings();
    await configureOpenRouter(requireOpenrouterKey());
    expect((await configurationOfKind('open_router'))?.model).toBe(requireOpenrouterModel());
    expect(await removeConfiguration('local')).toBe(true);
    await applyPendingChangesAndWait();
    await openChat();
    await startNewConversation();
    await waitForComposerModel(requireOpenrouterModel());
    await sendMessageAndWait('Reply with the single word: ok.');
    expect((await lastAssistantText()).toLowerCase()).toContain('ok');
  });
});
