/**
 * Helpers for project state introspection inside the running webview.
 */

import { waitForHealthy } from './health';
import { waitForShellReady } from './shell';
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
    const makeDefault = await $(`[data-testid="project-list-make-default-${slug}"]`);
    await makeDefault.waitForClickable({ timeout: 10_000 });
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
  await (await $('[data-testid="nav-chat"]')).click();
  await $('[data-testid="chat-tabs"]').waitForExist({
    timeout: 30_000,
    timeoutMsg: 'chat tab bar never appeared',
  });
  const tabsBefore = await chatTabCount();
  await openTabIn(project);
  await waitForChatTabCount(tabsBefore + 1, `no tab opened in '${project}'`);
  await browser.waitUntil(async () => await containersRunning(project), {
    timeout: startTimeoutMs,
    interval: 5_000,
    timeoutMsg: `the tab opened in '${project}' did not start its containers within ${startTimeoutMs}ms`,
  });
  await waitForHealthy(project);
  await (
    await $('[data-testid="chat-tab"][data-active="true"] [data-testid="chat-tab-close"]')
  ).click();
  await waitForChatTabCount(tabsBefore, `the tab opened in '${project}' did not close`);
}

async function openTabIn(project: string): Promise<void> {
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

async function chatTabCount(): Promise<number> {
  return (await $$('[data-testid="chat-tab"]').getElements()).length;
}

async function waitForChatTabCount(count: number, timeoutMsg: string): Promise<void> {
  await browser.waitUntil(async () => (await chatTabCount()) === count, {
    timeout: 15_000,
    timeoutMsg,
  });
}
