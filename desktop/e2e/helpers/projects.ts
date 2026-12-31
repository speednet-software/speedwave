/**
 * Helpers for project state introspection inside the running webview.
 */

import { waitForHealthy } from './health';
import { waitForShellReady } from './shell';
import { chatSpawn, waitForReadySession, type ChatSpawn } from './spawn-args';
import { invokeOr } from './tauri-invoke';

export async function projectRegistered(slug: string): Promise<boolean> {
  const projects = await invokeOr<{ projects: Array<{ name: string }> } | null>(
    null,
    'list_projects'
  );
  return projects?.projects.some((p) => p.name === slug) ?? false;
}

/** Opens the Projects view, looking up the nav entry and the project list on every attempt. */
export async function openProjects(timeoutMsg = 'project-list never opened'): Promise<void> {
  const listOpen = () => $('[data-testid="project-list"]').isExisting();
  await browser.waitUntil(
    async () => {
      if (await listOpen()) return true;
      await (await $('[data-testid="nav-projects"]')).click();
      return await listOpen();
    },
    { timeout: 30_000, interval: 500, timeoutMsg }
  );
}

export async function makeDefaultProject(slug: string, timeoutMs = 180_000): Promise<void> {
  await waitForShellReady();
  await openProjects();
  if ((await defaultProjectSlug()) !== slug) {
    // The star has opacity 0 until its row is hovered, and WebDriver treats that as not
    // displayed (waitForClickable never passes), so wait for it to exist and let click() move
    // the pointer onto it, like the remove button in spec 06.
    await (await $(`[data-testid="project-list-item-${slug}"]`)).moveTo();
    const makeDefault = await $(`[data-testid="project-list-make-default-${slug}"]`);
    await makeDefault.waitForExist({ timeout: 10_000 });
    await makeDefault.click();
  }
  await browser.waitUntil(async () => (await defaultProjectSlug()) === slug, {
    timeout: timeoutMs,
    timeoutMsg: `default_project did not become ${slug}`,
  });
  await waitForShellReady(timeoutMs);
}

export async function defaultProjectSlug(): Promise<string | null> {
  const projects = await invokeOr<{ default_project: string | null } | null>(null, 'list_projects');
  return projects?.default_project ?? null;
}

export async function filterByProject(project: string): Promise<void> {
  const filter = '[data-testid="project-filter"]';
  await $(filter).waitForExist({
    timeout: 10_000,
    timeoutMsg: `the project filter never appeared, so it cannot be set to '${project}'`,
  });
  await browser.waitUntil(
    async () => {
      if (await $(`${filter}[data-project="${project}"]`).isExisting()) return true;
      await browser.execute(
        (selector, value) => {
          const select = document.querySelector<HTMLSelectElement>(selector);
          if (!select) return;
          select.value = value;
          select.dispatchEvent(new Event('change', { bubbles: true }));
        },
        filter,
        project
      );
      return false;
    },
    {
      timeout: 10_000,
      interval: 250,
      timeoutMsg: `the project filter never showed '${project}'`,
    }
  );
}

/** Reads whether a project's containers are running, via the Tauri command. */
export async function containersRunning(project: string): Promise<boolean> {
  return invokeOr<boolean>(false, 'check_containers_running', { project });
}

export async function ensureProjectRunning(
  project: string,
  startTimeoutMs = 180_000
): Promise<void> {
  if (await containersRunning(project)) {
    await waitForHealthy(project);
    return;
  }
  await waitForShellReady();
  await openChatTabBar();
  const tabsBefore = await chatTabCount();
  await openTabIn(project);
  await closeOpenedTab(tabsBefore, project);
  await browser.waitUntil(async () => await containersRunning(project), {
    timeout: startTimeoutMs,
    interval: 5_000,
    timeoutMsg: `the tab opened in '${project}' did not start its containers within ${startTimeoutMs}ms`,
  });
  await waitForHealthy(project);
}

/** Replaces all chat tabs by one new tab in a project; needs the tab bar (the active tab must not be in a blocked project). */
export async function openOnlyTabIn(project: string): Promise<ChatSpawn> {
  const mark = await chatSpawn();
  await openChatTabBar();
  const tabsBefore = await chatTabCount();
  await openTabIn(project);
  await browser.waitUntil(
    async () => {
      const tabs = await $$('[data-testid="chat-tab"]').getElements();
      if (tabs.length <= tabsBefore) return false;
      return (await tabs[tabs.length - 1].getAttribute('data-active')) === 'true';
    },
    {
      timeout: 30_000,
      interval: 250,
      timeoutMsg: `the tab opened in '${project}' never became the active one`,
    }
  );
  await closeInactiveTabs();
  await $('[data-testid="chat-view"]').waitForExist({
    timeout: 180_000,
    timeoutMsg: `the chat of '${project}' never opened: its containers did not start or the project is blocked`,
  });
  return waitForReadySession(mark);
}

async function openChatTabBar(): Promise<void> {
  await (await $('[data-testid="nav-chat"]')).click();
  await $('[data-testid="chat-tabs"]').waitForExist({
    timeout: 30_000,
    timeoutMsg:
      'chat tab bar never appeared: the active tab must not be in a project that shows no_provider, auth_required or apply_required',
  });
}

async function closeInactiveTabs(): Promise<void> {
  await browser.waitUntil(
    async () => {
      const close = await $(
        '[data-testid="chat-tab"]:not([data-active="true"]) [data-testid="chat-tab-close"]'
      );
      if (!(await close.isExisting())) return (await chatTabCount()) === 1;
      await close.click();
      return false;
    },
    {
      timeout: 30_000,
      interval: 250,
      timeoutMsg:
        'the inactive chat tabs did not close, or the tab bar is hidden because the active project is blocked',
    }
  );
}

/** Opens a chat tab in a project through the new-tab menu; needs the tab bar (an unblocked active tab). */
export async function openTabIn(project: string): Promise<void> {
  if (!(await $('[data-testid="chat-tabs-new-menu"]').isEnabled())) {
    throw new Error(`cannot open a tab in '${project}': the chat tab limit is reached`);
  }
  const item = `[data-testid="chat-tabs-menu-item"][data-project="${project}"]`;
  await browser.waitUntil(
    async () => {
      if (await $(item).isExisting()) {
        await (await $(item)).click();
        return true;
      }
      const menuButton = await $('[data-testid="chat-tabs-new-menu"]');
      if ((await menuButton.getAttribute('aria-expanded')) !== 'true') await menuButton.click();
      return false;
    },
    {
      timeout: 30_000,
      interval: 500,
      timeoutMsg: `the new-tab menu never offered '${project}'`,
    }
  );
}

/**
 * Waits for a freshly opened tab and closes the active one with its close button.
 * Needs the tab bar: it is hidden once the active tab's project is blocked
 * (no_provider, auth_required, apply_required), so call it while the project is starting.
 */
export async function closeOpenedTab(tabsBefore: number, project: string): Promise<void> {
  let opened = false;
  let blocked = false;
  await browser.waitUntil(
    async () => {
      if (!(await $('[data-testid="chat-tabs"]').isExisting())) {
        blocked = true;
        return true;
      }
      if ((await chatTabCount()) <= tabsBefore) return opened;
      opened = true;
      const close = await $(
        '[data-testid="chat-tab"][data-active="true"] [data-testid="chat-tab-close"]'
      );
      if (await close.isExisting()) await close.click();
      return false;
    },
    {
      timeout: 15_000,
      interval: 250,
      timeoutMsg: `the tab opened in '${project}' did not open and close`,
    }
  );
  if (blocked) {
    throw new Error(
      `the tab bar disappeared before the tab opened in '${project}' was closed: its project is blocked and the tab stays open`
    );
  }
}

/**
 * Closes the active tab with Ctrl/Cmd+W, dispatched on the document: the shell handles the
 * shortcut there, and a native "Close Window" accelerator (macOS default menu) never sees it.
 * Works while the tab bar is hidden; the shell ignores it when only one tab is open.
 */
export async function closeActiveTabByShortcut(): Promise<void> {
  await browser.execute(() => {
    document.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'w', ctrlKey: true, bubbles: true, cancelable: true })
    );
  });
}

async function chatTabCount(): Promise<number> {
  return (await $$('[data-testid="chat-tab"]').getElements()).length;
}
