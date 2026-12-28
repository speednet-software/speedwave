/** Helpers for synchronising with the shell's `projectState` lifecycle. */

import { invokeOr } from './tauri-invoke';

export const RESTART_WAIT_MS = 360_000;

export const FLAKY_STEP_RETRIES = 3;

interface BarUi {
  errorText: string | null;
  present: boolean;
  applying: boolean;
}

interface RecreateRun {
  done: boolean;
  error: string | null;
}

interface PendingChangesView {
  plan: { services: { service: string; restart_needed: { reason: string } | null }[] };
}

/**
 * Waits until the shell's blocking overlay disappears (projectState ready).
 * @param timeoutMs - How long to wait for the overlay to clear.
 */
export async function waitForShellReady(timeoutMs = 60_000): Promise<void> {
  const overlay = await $('[data-testid="blocking-overlay"]');
  if (!(await overlay.isExisting())) return;
  await overlay.waitForExist({
    timeout: timeoutMs,
    reverse: true,
    timeoutMsg: `blocking-overlay still visible after ${timeoutMs}ms — projectState did not return to ready`,
  });
}

function readBarUi(): Promise<BarUi> {
  return browser.execute(() => ({
    errorText:
      document.querySelector('[data-testid="pending-changes-error"]')?.textContent?.trim() ?? null,
    present: document.querySelector('[data-testid="pending-changes-bar"]') !== null,
    applying:
      (document.querySelector('[data-testid="pending-changes-apply"]') as HTMLButtonElement | null)
        ?.disabled ?? false,
  }));
}

async function activeProjectName(): Promise<string> {
  const projects = await invokeOr<{ active_project: string | null } | null>(null, 'list_projects');
  const project = projects?.active_project;
  if (!project) throw new Error('no active project');
  return project;
}

/**
 * Clicks Apply in the pending-changes bar (provider/integration change) and
 * waits for the apply to finish. A save only refreshes the bar; the containers
 * change when the user applies.
 * @param timeoutMs - How long to wait for the apply to complete.
 */
export async function applyPendingChangesAndWait(timeoutMs = RESTART_WAIT_MS): Promise<void> {
  const btn = await $('[data-testid="pending-changes-apply"]');
  await btn.waitForExist({
    timeout: 60_000,
    timeoutMsg: 'pending-changes-apply never appeared: the change did not produce pending changes',
  });
  const before = await readBarUi();
  await btn.click();
  let sawApplying = false;
  const outcome = await browser.waitUntil(
    async () => {
      const now = await readBarUi();
      sawApplying ||= now.applying;
      if (!now.present) return { failure: null };
      if (now.applying) return false;
      if (now.errorText === null) return sawApplying ? { failure: null } : false;
      if (!sawApplying && now.errorText === before.errorText) return false;
      return { failure: now.errorText };
    },
    {
      timeout: timeoutMs,
      timeoutMsg: `pending-changes-bar still applying after ${timeoutMs}ms: the apply did not complete`,
    }
  );
  if (outcome.failure !== null) {
    throw new Error(`apply failed: ${outcome.failure || '(no error text)'}`);
  }
}

/** Services of the active project whose containers wait for a restart. */
export async function servicesWaitingForRestart(): Promise<string[]> {
  const project = await activeProjectName();
  const pending = await invokeOr<PendingChangesView | null>(null, 'get_pending_changes', {
    project,
  });
  if (!pending) throw new Error('get_pending_changes did not answer');
  return pending.plan.services.filter((s) => s.restart_needed !== null).map((s) => s.service);
}

/**
 * Waits for the apply the chat starts itself (a routed model pick) to finish:
 * first for the pick to leave containers waiting, then for none to wait.
 * @param timeoutMs - How long to wait for the apply to complete.
 */
export async function waitForChatApply(timeoutMs = RESTART_WAIT_MS): Promise<void> {
  await browser
    .waitUntil(async () => (await servicesWaitingForRestart()).length > 0, {
      timeout: 15_000,
      timeoutMsg: 'the pick never left containers waiting for a restart',
    })
    .catch(() => undefined);
  await browser.waitUntil(async () => (await servicesWaitingForRestart()).length === 0, {
    timeout: timeoutMs,
    timeoutMsg: `containers still waiting for a restart after ${timeoutMs}ms: the apply never finished`,
  });
}

/**
 * Recreates the active project's containers through the command behind the
 * System Health "restart all" button, independent of any pending change, and
 * waits for it to complete.
 * @param timeoutMs - How long to wait for the restart to complete.
 */
export async function requestBackendRestart(timeoutMs = RESTART_WAIT_MS): Promise<void> {
  const project = await activeProjectName();
  await browser.execute((name) => {
    const w = window as unknown as {
      __e2eRecreate: RecreateRun;
      __TAURI_INTERNALS__: {
        invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
      };
    };
    w.__e2eRecreate = { done: false, error: null };
    w.__TAURI_INTERNALS__
      .invoke('recreate_project_containers', { project: name })
      .then(() => {
        w.__e2eRecreate = { done: true, error: null };
      })
      .catch((e: unknown) => {
        w.__e2eRecreate = { done: true, error: String(e) };
      });
  }, project);
  const run = await browser.waitUntil(
    async () => {
      const now = await browser.execute(
        () => (window as unknown as { __e2eRecreate: RecreateRun }).__e2eRecreate
      );
      return now.done ? now : false;
    },
    {
      timeout: timeoutMs,
      timeoutMsg: `recreate_project_containers did not finish after ${timeoutMs}ms`,
    }
  );
  if (run.error !== null) throw new Error(`restart failed: ${run.error}`);
}
