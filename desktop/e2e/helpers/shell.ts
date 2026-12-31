/** Helpers for synchronising with the shell's `projectState` lifecycle. */

import { invokeOr } from './tauri-invoke';

export const RESTART_WAIT_MS = 360_000;

export const FLAKY_STEP_RETRIES = 3;

interface BarUi {
  errorText: string | null;
  present: boolean;
  applying: boolean;
  stale: boolean;
}

interface RecreateRun {
  done: boolean;
  reason: string | null;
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
    stale: document.querySelector('[data-testid="pending-changes-stale"]') !== null,
    applying:
      document.querySelector('[data-testid="pending-changes-apply"]')?.getAttribute('aria-busy') ===
      'true',
  }));
}

export async function applyPendingChangesAndWait(timeoutMs = RESTART_WAIT_MS): Promise<void> {
  if ((await applyOnce(timeoutMs)) === 'stale') {
    await waitForRefreshedBar();
    if ((await readBarUi()).present && (await applyOnce(timeoutMs)) === 'stale') {
      throw new Error('apply failed: the plan changed again after it was refreshed');
    }
  }
}

async function applyOnce(timeoutMs: number): Promise<'done' | 'stale'> {
  const btn = await $('[data-testid="pending-changes-apply"]');
  await btn.waitForExist({
    timeout: 60_000,
    timeoutMsg: 'pending-changes-apply never appeared: the change did not produce pending changes',
  });
  await btn.waitForEnabled({
    timeout: 30_000,
    timeoutMsg:
      'pending-changes-apply stayed disabled: the stack is not running or the app is not ready for an apply',
  });
  const before = await readBarUi();
  await btn.click();
  let sawApplying = false;
  const outcome = await browser.waitUntil(
    async () => {
      const now = await readBarUi();
      sawApplying ||= now.applying;
      if (!now.present) return { failure: null, stale: false };
      if (now.applying) return false;
      if (sawApplying && now.stale) return { failure: null, stale: true };
      if (now.errorText === null) return sawApplying ? { failure: null, stale: false } : false;
      if (!sawApplying && now.errorText === before.errorText) return false;
      return { failure: now.errorText, stale: false };
    },
    {
      timeout: timeoutMs,
      timeoutMsg: `pending-changes-bar still applying after ${timeoutMs}ms: the apply did not complete`,
    }
  );
  if (outcome.failure !== null) {
    throw new Error(`apply failed: ${outcome.failure || '(no error text)'}`);
  }
  return outcome.stale ? 'stale' : 'done';
}

async function waitForRefreshedBar(): Promise<void> {
  await browser.waitUntil(
    async () => {
      const now = await readBarUi();
      return (
        !now.present ||
        (!now.applying && (await $('[data-testid="pending-changes-apply"]').isEnabled()))
      );
    },
    {
      timeout: 30_000,
      timeoutMsg: 'the bar neither disappeared nor became ready after a stale apply',
    }
  );
}

export async function servicesWaitingForRestart(): Promise<string[]> {
  const project = await defaultProjectName();
  const pending = await invokeOr<PendingChangesView | null>(null, 'get_pending_changes', {
    project,
  });
  if (!pending) throw new Error('get_pending_changes did not answer');
  return pending.plan.services.filter((s) => s.restart_needed !== null).map((s) => s.service);
}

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

export async function requestBackendRestart(timeoutMs = RESTART_WAIT_MS): Promise<void> {
  const project = await defaultProjectName();
  await browser.execute((name) => {
    const w = window as unknown as {
      __e2eRecreate: RecreateRun;
      __TAURI_INTERNALS__: {
        invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
      };
    };
    w.__e2eRecreate = { done: false, reason: null };
    w.__TAURI_INTERNALS__
      .invoke('restart_project', { project: name })
      .then(() => {
        w.__e2eRecreate = { done: true, reason: null };
      })
      .catch((e: unknown) => {
        w.__e2eRecreate = { done: true, reason: String(e) };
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
      timeoutMsg: `restart_project did not finish after ${timeoutMs}ms`,
    }
  );
  if (run.reason !== null) throw new Error(`restart failed: ${run.reason}`);
}

export async function defaultProjectName(): Promise<string> {
  const projects = await invokeOr<{ default_project: string | null } | null>(null, 'list_projects');
  const project = projects?.default_project;
  if (!project) throw new Error('no default project');
  return project;
}
