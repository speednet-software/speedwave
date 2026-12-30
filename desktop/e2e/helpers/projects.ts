/**
 * Helpers for project state introspection inside the running webview.
 */

import { waitForHealthy } from './health';
import { waitForShellReady } from './shell';
import { invokeCommand, invokeOr } from './tauri-invoke';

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
  startTimeoutMs = 150_000
): Promise<void> {
  if (!(await containersRunning(project))) {
    const { script } = await browser.getTimeouts();
    await browser.setTimeout({ script: startTimeoutMs });
    try {
      const started = await invokeCommand<null>('start_containers', { project });
      if (!started.ok)
        throw new Error(`start_containers failed for '${project}': ${started.reason}`);
    } finally {
      await browser.setTimeout({ script });
    }
  }
  await waitForHealthy(project);
}
