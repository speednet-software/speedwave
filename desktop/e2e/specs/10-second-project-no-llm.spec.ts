/**
 * No-LLM Chat Gating E2E test.
 *
 * The e2e-second project (created by spec 06 with no LLM provider) must block
 * chat access: navigating to /chat renders the choose-a-provider surface
 * (chat-view-no-provider) instead of the composer. This is the positive
 * assertion of the product rule "chat is only available once an LLM provider
 * is configured".
 *
 * Runs after spec 09 and before spec 07 (factory reset, always last).
 * All assertions use data-testid attributes, never UX-volatile text.
 */

import {
  makeDefaultProject,
  defaultProjectSlug,
  openTabIn,
  closeActiveTabByShortcut,
} from '../helpers/projects';
import { waitForShellReady } from '../helpers/shell';

const SECOND_PROJECT_NAME = 'e2e-second';

describe('No-LLM Chat Gating (second project)', function () {
  before(async function () {
    this.timeout(180_000);
    await makeDefaultProject(SECOND_PROJECT_NAME);
    expect(await defaultProjectSlug()).toBe(SECOND_PROJECT_NAME);
    // makeDefaultProject does not move the chat: open a tab in the project from the
    // tab bar of the e2e-test tab, before the new tab blocks and hides the bar.
    await (await $('[data-testid="nav-chat"]')).click();
    await $('[data-testid="chat-tabs"]').waitForExist({
      timeout: 30_000,
      timeoutMsg: 'chat tab bar never appeared: the active tab must not be in a blocked project',
    });
    await openTabIn(SECOND_PROJECT_NAME);
  });

  after(async function () {
    this.timeout(60_000);
    // The blocked tab hides the tab bar, so it closes with the shell shortcut. Later specs
    // (11, 15, 18, 22) expect the chat to show e2e-test's tab only.
    await waitForShellReady();
    await (await $('[data-testid="nav-chat"]')).click();
    await browser.waitUntil(
      async () => {
        if (!(await $('[data-testid="chat-view-no-provider"]').isExisting())) {
          // The tab bar is back once the active tab is not blocked; e2e-test needs no readiness here.
          return await $('[data-testid="chat-tabs"]').isExisting();
        }
        await closeActiveTabByShortcut();
        return false;
      },
      {
        timeout: 30_000,
        interval: 1_000,
        timeoutMsg: `the tab of the no-provider project '${SECOND_PROJECT_NAME}' did not close`,
      }
    );
  });

  it('blocks /chat with the choose-a-provider surface', async function () {
    this.timeout(60_000);
    await (await $('[data-testid="nav-chat"]')).click();

    const blocked = await $('[data-testid="chat-view-no-provider"]');
    await blocked.waitForExist({ timeout: 30_000 });
  });

  it('renders no composer / chat input for a no-provider project', async function () {
    this.timeout(15_000);
    expect(await $('[data-testid="chat-input"]').isExisting()).toBe(false);
    expect(await $('[data-testid="chat-view"]').isExisting()).toBe(false);
  });

  it('offers a link to the LLM provider of the project out of the blocked state', async function () {
    this.timeout(15_000);
    const link = await $('[data-testid="chat-view-no-provider"] a');
    expect(await link.getAttribute('href')).toContain(`/projects/${SECOND_PROJECT_NAME}/llm`);
  });

  it('shows the block on a direct /chat navigation too', async function () {
    this.timeout(30_000);
    await browser.execute(() => (window.location.href = '/chat'));
    const blocked = await $('[data-testid="chat-view-no-provider"]');
    await blocked.waitForExist({ timeout: 30_000 });
  });

  it('opens the LLM provider of the project from the block link', async function () {
    this.timeout(30_000);
    await browser.waitUntil(
      async () => {
        try {
          await (await $('[data-testid="chat-view-no-provider"] a')).click();
          return true;
        } catch {
          return false;
        }
      },
      { timeout: 15_000, interval: 500 }
    );
    await $('[data-testid="settings-llm-provider-anthropic"]').waitForExist({ timeout: 30_000 });
  });
});
