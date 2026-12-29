import { Injectable, computed, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import {
  addProject,
  checkContainersRunning,
  getAuthStatus,
  getBundleReconcileState,
  getSystemHealth,
  applyPendingChanges,
  invalidateSlashCache,
  listProjects,
  removeProject,
  retryBundleReconcile,
  runSystemCheck,
  setDefaultProject,
  startContainers,
} from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import type { BundleReconcileStatus, ProjectEntry, ProjectList } from '../models/update';
import { CLOUDSTORAGE_TCC_PREFIX, cloudstorageProviderDisplayName } from './cloudstorage-prefix';
import { HealthStoreService } from './health-store.service';
import type { SystemHealthReport } from '../models/health';
import type { ApplyOutcome } from '../models/pending-changes';

/** Poll cadence for the post-start health gate. */
export const HEALTH_GATE_POLL_MS = 1500;
/** Give up on the health gate after this long and surface an error. */
export const HEALTH_GATE_TIMEOUT_MS = 120_000;

/**
 * Human-readable reason for a failed health gate.
 * @param report - Last health snapshot, or null if none arrived.
 * @param project - Project name the gate waited for.
 */
export function unhealthySummary(report: SystemHealthReport | null, project: string): string {
  if (!report) return 'System did not become healthy: health status unavailable.';
  const reasons: string[] = [];
  if (!report.vm.running) reasons.push('VM not running');
  if (report.read_error) reasons.push(`stacks unreadable: ${report.read_error}`);
  const stack = report.projects.find((p) => p.name === project);
  if (!stack) reasons.push('project has no containers');
  const down = (stack?.services ?? []).filter((s) => s.state !== 'running').map((s) => s.name);
  if (down.length > 0) reasons.push(`services not running: ${down.join(', ')}`);
  return `System did not become healthy: ${reasons.join('; ') || 'unknown reason'}.`;
}

/** Lifecycle status of the project + container lifecycle. */
export type ProjectStatus =
  | 'loading'
  | 'system_check'
  | 'check_failed'
  | 'checking'
  | 'starting'
  | 'rebuilding'
  | 'auth_required'
  | 'no_provider'
  | 'ready'
  | 'error';

/** Start state of one project's stack: where it is, and what stopped it. */
export interface ProjectStart {
  status: ProjectStatus;
  error: string;
  errorKind?: 'cloudstorage_tcc_required';
  failureProvider?: string;
  failureProjectDir?: string;
  failedStep: ProjectStatus | null;
}

const NOT_STARTED: ProjectStart = { status: 'loading', error: '', failedStep: null };
const CLEARED_FAILURE = {
  error: '',
  errorKind: undefined,
  failureProvider: undefined,
  failureProjectDir: undefined,
  failedStep: null,
} as const;

/** Backend-derived auth readiness (Rust `AuthReadiness`, snake_case wire values). */
export type AuthReadiness = 'no_provider' | 'ready' | 'auth_required';

/** Claude Code's sign-in verdict (Rust `OauthSignIn`, snake_case wire values). */
export type OauthSignIn = 'verified' | 'saved_unverified' | 'none';

type ApplyChangesOutcome = 'applied' | 'stale' | 'skipped' | 'failed';

interface ApplyAttempt {
  outcome: ApplyChangesOutcome;
  applied: string[];
  error: string;
}

/** Backend response from the `get_auth_status` Tauri command. */
export interface AuthStatusResponse {
  /** Backend-derived discriminant (SSOT: Rust `AuthReadiness::derive`). */
  status?: AuthReadiness;
  api_key_configured: boolean;
  /** True only when Claude Code in the running container reports a sign-in. */
  oauth_authenticated: boolean;
  /** Claude Code's sign-in verdict; absent in older payloads. */
  oauth_sign_in?: OauthSignIn;
  /**
   * Whether the active provider needs Anthropic auth at all (R7); `false` for
   * non-anthropic providers, so the gate must not block on the credential flags.
   */
  needs_anthropic_auth: boolean;
  /** False when the project has no active provider (logout) → "choose a provider". */
  provider_configured: boolean;
}

/**
 * Passes the backend `status` discriminant through (SSOT: Rust `AuthReadiness::derive`).
 * @param auth - Raw auth status from the backend.
 */
export function authStatusToProjectStatus(auth: AuthStatusResponse): AuthReadiness {
  if (auth.status) return auth.status;
  if (!auth.provider_configured) return 'no_provider';
  if (!auth.needs_anthropic_auth || auth.api_key_configured || auth.oauth_authenticated) {
    return 'ready';
  }
  return 'auth_required';
}

/** SSOT for the start state of every project's stack, the project lists and the container lifecycle. */
@Injectable({ providedIn: 'root' })
export class ProjectStateService {
  readonly defaultProject = signal<string | null>(null);
  readonly viewProject = signal<string | null>(null);
  readonly projects = signal<readonly ProjectEntry[]>([]);
  readonly bootProject = signal<string | null>(null);
  private readonly starts = signal<ReadonlyMap<string, ProjectStart>>(new Map());
  /** Start status of the project the app started with; the blocking overlay of the shell follows it. */
  readonly status = computed(() => this.statusOf(this.bootProject()));
  private readonly restartingSignal = signal(false);
  /** Whether a container restart runs (signal read). */
  get restarting(): boolean {
    return this.restartingSignal();
  }
  /**
   * Marks a container restart as running or finished.
   * @param v - Whether a restart runs.
   */
  set restarting(v: boolean) {
    this.restartingSignal.set(v);
  }
  restartInFlight: Promise<void> | null = null;
  restartProject: string | null = null;
  restartError = '';

  /**
   * Whether a container restart of this project runs.
   * @param project - The project to ask about.
   */
  restartsOf(project: string): boolean {
    return this.restarting && this.restartProject === project;
  }

  /**
   * The container restart of this project that is still settling, if any.
   * @param project - The project to ask about.
   */
  restartInFlightOf(project: string): Promise<void> | null {
    return this.restartProject === project ? this.restartInFlight : null;
  }

  /** Error text of the project the app started with. */
  get error(): string {
    return this.startOf(this.bootProject()).error;
  }

  /** Structured kind of the start error of the project the app started with. */
  get errorKind(): ProjectStart['errorKind'] {
    return this.startOf(this.bootProject()).errorKind;
  }

  /** CloudStorage provider display name when `errorKind` is set. */
  get failureProvider(): string | undefined {
    return this.startOf(this.bootProject()).failureProvider;
  }

  /** Absolute path to the project directory that triggered the CloudStorage failure. */
  get failureProjectDir(): string | undefined {
    return this.startOf(this.bootProject()).failureProjectDir;
  }

  private initialized = false;
  private systemChecked = false;
  private tauri = inject(TauriService);
  private log = inject(LoggerService);
  private healthStore = inject(HealthStoreService);
  private changeListeners: Array<() => void> = [];
  private readyListeners: Array<(project: string) => void> = [];
  private restartListeners: Array<(project: string) => void> = [];
  private restartBeginListeners: Array<(project: string) => Promise<void>> = [];
  private restartFailedListeners: Array<(project: string) => void> = [];
  private restartAbandonedListeners: Array<(project: string) => void> = [];
  private failedListeners: Array<(error: string, project: string) => void> = [];
  private settledListeners: Array<(project: string | null) => void> = [];
  private removedListeners: Array<(project: string) => void> = [];

  /**
   * Start state of a project; a project nothing started yet is `loading`.
   * @param project - The project name.
   */
  startOf(project: string | null): ProjectStart {
    return (project !== null && this.starts().get(project)) || NOT_STARTED;
  }

  /**
   * Start status of a project (signal read).
   * @param project - The project name.
   */
  statusOf(project: string | null): ProjectStatus {
    return this.startOf(project).status;
  }

  /**
   * Sets the start status of a project and clears its error when the status is not `error`.
   * @param project - The project name.
   * @param status - The new status.
   */
  setStatus(project: string, status: ProjectStatus): void {
    const prior = this.startOf(project);
    const keepsError = status === 'error' || status === 'check_failed';
    this.writeStart(project, {
      ...prior,
      status,
      ...(keepsError ? {} : CLEARED_FAILURE),
    });
  }

  /**
   * Marks a project's start as failed with the step it failed at.
   * @param project - The project name.
   * @param message - The error text.
   */
  failStart(project: string, message: string): void {
    this.writeStart(project, {
      ...this.startOf(project),
      status: 'error',
      error: message,
      failedStep: this.stepBeingRun(project),
    });
  }

  private stepBeingRun(project: string): ProjectStatus | null {
    const { status, failedStep } = this.startOf(project);
    return status === 'error' || status === 'check_failed' ? failedStep : status;
  }

  private writeStart(project: string, next: ProjectStart): void {
    const map = new Map(this.starts());
    map.set(project, next);
    this.starts.set(map);
  }

  /**
   * Registers a callback invoked on every state mutation. Returns unsubscribe.
   * @param cb - The callback to invoke on change.
   */
  onChange(cb: () => void): () => void {
    this.changeListeners.push(cb);
    return () => {
      this.changeListeners = this.changeListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Registers a callback invoked when a project becomes ready. Returns unsubscribe.
   * @param cb - The callback to invoke with the project that is ready.
   */
  onProjectReady(cb: (project: string) => void): () => void {
    this.readyListeners.push(cb);
    return () => {
      this.readyListeners = this.readyListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Fires on container-restart completion (distinct from plain ready) so the chat layer resumes
   * the live session across a model switch. Returns unsubscribe.
   * @param cb - The callback to invoke with the restarted project on restart completion.
   */
  onRestartComplete(cb: (project: string) => void): () => void {
    this.restartListeners.push(cb);
    return () => {
      this.restartListeners = this.restartListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Fires the restart-complete listeners (test seam + restart path).
   * @param project - The project whose containers were restarted.
   */
  notifyRestartComplete(project: string): void {
    for (const cb of this.restartListeners) cb(project);
  }

  /**
   * Subscribe to fire (and be awaited) BEFORE a container restart begins.
   * @param cb - Listener invoked before restart; unsubscribe via the returned function.
   */
  onRestartBegin(cb: (project: string) => Promise<void>): () => void {
    this.restartBeginListeners.push(cb);
    return () => {
      this.restartBeginListeners = this.restartBeginListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Subscribe to a container restart that began and failed, so work held for it can go on.
   * @param cb - Listener invoked after the failure; unsubscribe via the returned function.
   */
  onRestartFailed(cb: (project: string) => void): () => void {
    this.restartFailedListeners.push(cb);
    return () => {
      this.restartFailedListeners = this.restartFailedListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Subscribe to a restart that began but left the claude container as it was, so an interrupted turn can resume.
   * @param cb - Listener invoked when the restart ended without recreating claude; unsubscribe via the returned function.
   */
  onRestartAbandoned(cb: (project: string) => void): () => void {
    this.restartAbandonedListeners.push(cb);
    return () => {
      this.restartAbandonedListeners = this.restartAbandonedListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Awaits all begin-callbacks; a failing pre-restart hook must not block the restart.
   * @param project - The project about to restart.
   */
  private async notifyRestartBegin(project: string): Promise<void> {
    for (const cb of this.restartBeginListeners) {
      try {
        await cb(project);
      } catch {}
    }
  }

  /**
   * Registers a callback invoked when a project's start fails. Returns unsubscribe.
   * @param cb - The callback to invoke with the error string and the project.
   */
  onProjectFailed(cb: (error: string, project: string) => void): () => void {
    this.failedListeners.push(cb);
    return () => {
      this.failedListeners = this.failedListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Registers a callback invoked when a project's start ends, a project is removed or the project a
   * view shows changes. Returns unsubscribe.
   * @param cb - The callback to invoke on settled.
   */
  onProjectSettled(cb: (project: string | null) => void): () => void {
    this.settledListeners.push(cb);
    return () => {
      this.settledListeners = this.settledListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Registers a callback invoked after a project was removed. Returns unsubscribe.
   * @param cb - The callback to invoke with the name of the removed project.
   */
  onProjectRemoved(cb: (project: string) => void): () => void {
    this.removedListeners.push(cb);
    return () => {
      this.removedListeners = this.removedListeners.filter((l) => l !== cb);
    };
  }

  /** Idempotent init: registers Tauri listeners, loads the projects and starts the default project. */
  async init(): Promise<void> {
    if (this.initialized) return;
    this.initialized = true;
    await this.setupListeners();
    try {
      const result = await listProjects<ProjectList>(this.tauri);
      this.projects.set(result.projects);
      this.defaultProject.set(result.default_project);
      this.viewProject.set(result.default_project);
      this.bootProject.set(result.default_project);

      const bundleStatus = await getBundleReconcileState<BundleReconcileStatus>(this.tauri);
      if (bundleStatus.in_progress && result.default_project) {
        this.setStatus(result.default_project, 'rebuilding');
        this.notifyChange();
      } else {
        await this.ensureContainersRunning();
      }
    } catch (err) {
      if (!this.tauri.isRunningInTauri()) {
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      this.failStart(this.bootProject() ?? '', msg);
      this.log.error(`[ProjectStateService] init failed: ${msg}`);
      this.notifyChange();
    }
  }

  /** Reads the project list and the default project again, after an add, a removal or a default change. */
  async reloadProjects(): Promise<void> {
    try {
      const refreshed = await listProjects<ProjectList>(this.tauri);
      this.projects.set(refreshed.projects);
      this.defaultProject.set(refreshed.default_project);
      const viewed = this.viewProject();
      if (viewed === null || !refreshed.projects.some((p) => p.name === viewed)) {
        this.viewProject.set(refreshed.default_project);
      }
      this.notifyChange();
    } catch {}
  }

  /** Latch: exactly one container flow at a time per project (status alone is event-mutable). */
  private readonly ensureInFlight = new Set<string>();

  /**
   * Starts the stack of a project that nothing started yet; a started, starting or failed project is left alone.
   * @param project - The project a chat tab opens in.
   */
  async ensureStarted(project: string): Promise<void> {
    if (this.statusOf(project) !== 'loading' || project === this.bootProject()) return;
    await this.ensureContainersRunning(project);
  }

  /**
   * Checks OS prereqs, then verifies the containers of a project run, starting them if not.
   * @param project - The project to start; the one the app started with when omitted.
   */
  async ensureContainersRunning(project: string | null = this.bootProject()): Promise<void> {
    const status = project === null ? null : this.statusOf(project);
    if (
      project === null ||
      this.ensureInFlight.has(project) ||
      status === 'system_check' ||
      status === 'checking' ||
      status === 'starting' ||
      status === 'auth_required'
    ) {
      return;
    }
    this.ensureInFlight.add(project);
    try {
      await this.ensureContainersRunningInner(project);
    } finally {
      this.ensureInFlight.delete(project);
    }
  }

  /**
   * Body of `ensureContainersRunning`; only the latched wrapper may call it.
   * @param project - The project to bring up.
   */
  private async ensureContainersRunningInner(project: string): Promise<void> {
    if (!(await this.passSystemCheck(project))) return;

    this.setStatus(project, 'checking');
    this.notifyChange();
    try {
      const running = await checkContainersRunning<boolean>(this.tauri, { project });
      if (!running) {
        this.setStatus(project, 'starting');
        this.notifyChange();
        await startContainers(this.tauri, { project });
      }
      const auth = await getAuthStatus<AuthStatusResponse>(this.tauri, { project });
      const next = authStatusToProjectStatus(auth);
      if (next === 'ready') {
        await this.waitForSystemHealthy(project);
      }
      this.setStatus(project, next);
    } catch (err) {
      this.recordStartFailure(project, String(err));
    }
    this.notifyChange();
    this.announceStartResult(project);
  }

  private async passSystemCheck(project: string): Promise<boolean> {
    if (this.systemChecked) return true;
    this.setStatus(project, 'system_check');
    this.notifyChange();
    try {
      await runSystemCheck(this.tauri);
      this.systemChecked = true;
    } catch (err) {
      this.writeStart(project, {
        ...this.startOf(project),
        status: 'check_failed',
        error: String(err),
        failedStep: 'system_check',
      });
      this.notifyChange();
    }
    return this.systemChecked;
  }

  private recordStartFailure(project: string, msg: string): void {
    const failedStep = this.stepBeingRun(project);
    if (msg.startsWith('System check failed:')) {
      this.writeStart(project, { status: 'check_failed', error: msg, failedStep });
    } else if (msg.startsWith(CLOUDSTORAGE_TCC_PREFIX)) {
      const body = msg.slice(CLOUDSTORAGE_TCC_PREFIX.length);
      const pipeIdx = body.indexOf('|');
      this.writeStart(project, {
        status: 'error',
        error: msg,
        errorKind: 'cloudstorage_tcc_required',
        failureProvider:
          pipeIdx >= 0 ? cloudstorageProviderDisplayName(body.slice(0, pipeIdx)) : undefined,
        failureProjectDir: pipeIdx >= 0 ? body.slice(pipeIdx + 1) : undefined,
        failedStep,
      });
    } else {
      this.writeStart(project, { status: 'error', error: msg, failedStep });
    }
  }

  private announceStartResult(project: string): void {
    const status = this.statusOf(project);
    if (status === 'ready') {
      this.notifyReady(project);
      this.notifySettled(project);
    } else if (status === 'error' || status === 'check_failed') {
      this.notifyFailed(this.startOf(project).error, project);
      this.notifySettled(project);
    } else if (status === 'auth_required') {
      this.notifySettled(project);
    }
  }

  /** Overridable in tests; production values come from the module constants. */
  healthGatePollMs = HEALTH_GATE_POLL_MS;
  healthGateTimeoutMs = HEALTH_GATE_TIMEOUT_MS;

  private async waitForSystemHealthy(project: string): Promise<void> {
    const deadline = Date.now() + this.healthGateTimeoutMs;
    let last: SystemHealthReport | null = null;
    for (;;) {
      try {
        const report = await getSystemHealth<SystemHealthReport | undefined>(this.tauri, {});
        if (!report) return;
        this.healthStore.health.set(report);
        if (projectServicesRunning(report, project)) return;
        last = report;
      } catch {}
      if (Date.now() >= deadline) {
        throw new Error(unhealthySummary(last, project));
      }
      await new Promise((resolve) => setTimeout(resolve, this.healthGatePollMs));
    }
  }

  /**
   * Re-checks Claude auth status after the user completes authentication.
   * @param project - The project to check.
   */
  async retryAuth(project: string): Promise<void> {
    try {
      const auth = await getAuthStatus<AuthStatusResponse>(this.tauri, { project });
      const next = authStatusToProjectStatus(auth);
      if (next === 'ready') {
        await this.waitForSystemHealthy(project);
        this.setStatus(project, 'ready');
        this.notifyChange();
        this.notifyReady(project);
        this.notifySettled(project);
      } else {
        this.setStatus(project, next);
        this.notifyChange();
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.failStart(project, msg);
      this.log.error(`[ProjectStateService] retryAuth check failed: ${msg}`);
      this.notifyChange();
      this.notifyFailed(msg, project);
      this.notifySettled(project);
    }
  }

  /**
   * Applies a pre-fetched auth status without an extra Tauri round-trip.
   * @param project - The project the status belongs to.
   * @param auth - The auth status response from the backend.
   */
  applyAuthStatus(project: string, auth: AuthStatusResponse): void {
    if (auth.oauth_sign_in === 'saved_unverified') return;
    const next = authStatusToProjectStatus(auth);
    const current = this.statusOf(project);
    if (next === 'ready') {
      if (current === 'auth_required' || current === 'no_provider') {
        this.setStatus(project, 'ready');
        this.notifyChange();
        this.notifyReady(project);
        this.notifySettled(project);
      }
      return;
    }
    if (current === 'ready' || current === next) return;
    this.setStatus(project, next);
    this.notifyChange();
  }

  /**
   * Force-sets status to no_provider, skipping the never-downgrade guard.
   * @param project - The project that lost its provider.
   */
  forceUnconfigured(project: string): void {
    this.setStatus(project, 'no_provider');
    this.notifyChange();
  }

  /**
   * Retries container startup after a CloudStorage TCC (or other transient) error.
   * Resets error state and re-runs `ensureContainersRunning`.
   * @param project - The project to start again; the one the app started with when omitted.
   */
  async retry(project: string | null = this.bootProject()): Promise<void> {
    if (project === null) return;
    this.setStatus(project, 'loading');
    this.notifyChange();
    try {
      await retryBundleReconcile(this.tauri);
    } catch (err) {
      this.log.warn(`retry_bundle_reconcile failed: ${String(err)}`);
    }
    await this.ensureContainersRunning(project);
  }

  /**
   * Applies the pending changes of a project.
   * @param project - the project to apply
   * @param expected - the plan id the user saw, or `null` for whatever is pending
   * @param recreatesClaude - whether the plan recreates the claude container
   */
  async applyChanges(
    project: string | null,
    expected: string | null,
    recreatesClaude: boolean
  ): Promise<ApplyChangesOutcome> {
    if (project === null || this.restarting) return 'skipped';
    this.restarting = true;
    this.restartProject = project;
    this.restartError = '';
    this.notifyChange();
    const run = this.runApply(project, expected, recreatesClaude);
    const done = run.then(
      () => undefined,
      () => undefined
    );
    this.restartInFlight = done;
    try {
      return await run;
    } finally {
      if (this.restartInFlight === done) this.restartInFlight = null;
    }
  }

  private async runApply(
    project: string,
    expected: string | null,
    recreatesClaude: boolean
  ): Promise<ApplyChangesOutcome> {
    if (recreatesClaude) await this.notifyRestartBegin(project);
    const attempt = await this.attemptApply(project, expected);
    this.restarting = false;
    await this.settleApply(project, attempt, recreatesClaude);
    return attempt.outcome;
  }

  private async attemptApply(project: string, expected: string | null): Promise<ApplyAttempt> {
    let attempt: ApplyAttempt = { outcome: 'failed', applied: [], error: '' };
    try {
      const result = await applyPendingChanges<ApplyOutcome>(this.tauri, { project, expected });
      if (result.status === 'stale') {
        attempt = { outcome: 'stale', applied: [], error: '' };
      } else {
        attempt = { outcome: 'applied', applied: result.applied, error: '' };
        await this.invalidateSlash(project);
      }
    } catch (e: unknown) {
      attempt.error = e instanceof Error ? e.message : String(e);
    }
    return attempt;
  }

  private async settleApply(
    project: string,
    attempt: ApplyAttempt,
    interrupted: boolean
  ): Promise<void> {
    this.restartError = attempt.error;
    this.notifyChange();
    const recreated = attempt.applied.includes('claude');
    if (attempt.outcome === 'applied') {
      if (this.statusOf(project) === 'auth_required') await this.retryAuth(project);
      this.notifyReady(project);
      this.notifySettled(project);
      if (recreated) this.notifyRestartComplete(project);
    }
    if (attempt.outcome !== 'applied') {
      for (const cb of this.restartFailedListeners) cb(project);
    }
    if (interrupted && !recreated && attempt.outcome !== 'failed') {
      for (const cb of this.restartAbandonedListeners) cb(project);
    }
  }

  private async invalidateSlash(project: string): Promise<void> {
    try {
      await invalidateSlashCache(this.tauri, { projectId: project });
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      this.log.warn(`[ProjectStateService] invalidate_slash_cache failed: ${msg}`);
    }
  }

  /**
   * Chooses the project the views outside the chat show; changes no tab and no default project.
   * @param name - The project name.
   */
  setViewProject(name: string): void {
    if (this.viewProject() === name) return;
    this.viewProject.set(name);
    this.notifyChange();
    this.notifySettled(name);
  }

  /**
   * Marks a project as the one new sessions and the CLI use when none is named.
   * @param name - The project name.
   */
  async makeDefault(name: string): Promise<void> {
    await setDefaultProject(this.tauri, { name });
    this.defaultProject.set(name);
    this.notifyChange();
  }

  /**
   * The ONLY way to add projects from the frontend.
   * @param name - The project name.
   * @param dir - The project directory path.
   */
  async addProject(name: string, dir: string): Promise<void> {
    await addProject(this.tauri, { name, dir });
    await this.reloadProjects();
  }

  /**
   * The ONLY way to remove projects from the frontend.
   * @param name - The project to remove.
   */
  async removeProject(name: string): Promise<void> {
    await removeProject(this.tauri, { name });
    for (const cb of this.removedListeners) cb(name);
    await this.reloadProjects();
    this.notifySettled(null);
  }

  private async setupListeners(): Promise<void> {
    try {
      await this.tauri.listen<BundleReconcileStatus>('bundle_reconcile_status', (event) => {
        for (const project of this.starts().keys())
          this.followBundleReconcile(project, event.payload);
      });
    } catch {}
  }

  private followBundleReconcile(project: string, status: BundleReconcileStatus): void {
    const current = this.statusOf(project);
    const busy =
      current === 'starting' ||
      current === 'checking' ||
      current === 'system_check' ||
      current === 'check_failed' ||
      current === 'loading' ||
      current === 'auth_required';
    if (busy) return;
    if (status.in_progress) {
      this.setStatus(project, 'rebuilding');
      this.notifyChange();
    } else if (status.last_error) {
      this.failStart(project, status.last_error);
      this.notifyChange();
    } else if (current === 'rebuilding') {
      void this.ensureContainersRunning(project);
    }
  }

  private notifyChange(): void {
    for (const cb of this.changeListeners) cb();
  }

  private notifyReady(project: string): void {
    for (const cb of this.readyListeners) cb(project);
  }

  private notifyFailed(error: string, project: string): void {
    for (const cb of this.failedListeners) cb(error, project);
  }

  private notifySettled(project: string | null): void {
    for (const cb of this.settledListeners) cb(project);
  }
}

function projectServicesRunning(report: SystemHealthReport, project: string): boolean {
  const stack = report.projects.find((p) => p.name === project);
  return (
    report.vm.running &&
    report.read_error === null &&
    stack !== undefined &&
    stack.services.length > 0 &&
    stack.services.every((s) => s.state === 'running')
  );
}
