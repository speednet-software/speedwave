/**
 * Helpers for project state introspection inside the running webview.
 */

import { waitForShellReady } from './shell';
import { invokeOr } from './tauri-invoke';

export async function defaultProjectSlug(): Promise<string | null> {
  const projects = await invokeOr<{ default_project: string | null } | null>(null, 'list_projects');
  return projects?.default_project ?? null;
}

export async function projectRegistered(slug: string): Promise<boolean> {
  const projects = await invokeOr<{ projects: Array<{ name: string }> } | null>(
    null,
    'list_projects'
  );
  return projects?.projects.some((p) => p.name === slug) ?? false;
}

/** Opens the project switcher, looking up the pill and the dropdown on every attempt. */
export async function openProjectSwitcher(
  timeoutMsg = 'project-switcher-dropdown never opened'
): Promise<void> {
  const dropdownOpen = () => $('[data-testid="project-switcher-dropdown"]').isExisting();
  await browser.waitUntil(
    async () => {
      if (await dropdownOpen()) return true;
      await (await $('[data-testid="project-pill"]')).click();
      return await dropdownOpen();
    },
    { timeout: 30_000, interval: 500, timeoutMsg }
  );
}

export async function makeDefaultProject(slug: string, timeoutMs = 180_000): Promise<void> {
  await waitForShellReady();
  await openProjectSwitcher();
  if ((await defaultProjectSlug()) !== slug) {
    const makeDefault = await $(`[data-testid="project-switcher-make-default-${slug}"]`);
    await makeDefault.waitForClickable({ timeout: 10_000 });
    await makeDefault.click();
  }
  await (await $(`[data-testid="project-switcher-item-${slug}"]`)).click();
  await browser.waitUntil(async () => (await defaultProjectSlug()) === slug, {
    timeout: timeoutMs,
    timeoutMsg: `default_project did not become ${slug}`,
  });
  await waitForShellReady(timeoutMs);
}

/** Reads whether a project's containers are running, via the Tauri command. */
export async function containersRunning(project: string): Promise<boolean> {
  return invokeOr<boolean>(false, 'check_containers_running', { project });
}
