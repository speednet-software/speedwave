import { Injectable, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import {
  addProject,
  checkContainersRunning,
  getAuthStatus,
  getBundleReconcileState,
  getPendingChanges,
  getSystemHealth,
  applyPendingChanges,
  invalidateSlashCache,
  listProjects,
  removeProject,
  retryBundleReconcile,
  runSystemCheck,
  startContainers,
  switchProject,
} from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import type {
  BundleReconcileStatus,
  ProjectEntry,
  ProjectList,
  ProjectSwitchFailedPayload,
} from '../models/update';
import { CLOUDSTORAGE_TCC_PREFIX, cloudstorageProviderDisplayName } from './cloudstorage-prefix';
import { HealthStoreService } from './health-store.service';
import type { SystemHealthReport } from '../models/health';
import type { ApplyOutcome, PendingChanges, PendingPlan } from '../models/pending-changes';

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
  | 'apply_required'
  | 'ready'
  | 'switching'
  | 'error';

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

const STACK_STOPPED = 'Containers are not running. Click Retry to start them.';

const RECOVERABLE: ProjectStatus[] = ['auth_required', 'no_provider', 'apply_required'];
const REFRESHABLE: ProjectStatus[] = ['ready', ...RECOVERABLE];

const SKIPPED_APPLY: ApplyAttempt = { outcome: 'skipped', applied: [], error: '' };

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

/** SSOT for project lifecycle state (switching, adding, container lifecycle, reconcile). */
@Injectable({ providedIn: 'root' })
export class ProjectStateService {
  readonly activeProject = signal<string | null>(null);
  targetProject: string | null = null;
  projects: ProjectEntry[] = [];
  readonly status = signal<ProjectStatus>('loading');
  private statusWrites = 0;
  error = '';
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
  restartError = '';
  private switchesStarted = 0;

  /**
   * Structured error kind set when a CloudStorage TCC failure is detected.
   * `'cloudstorage_tcc_required'` routes the shell to `<app-cloudstorage-modal>`.
   */
  errorKind?: 'cloudstorage_tcc_required';
  /** CloudStorage provider display name (e.g. "OneDrive") when errorKind is set. */
  failureProvider?: string;
  /** Absolute path to the project directory that triggered the TCC failure. */
  failureProjectDir?: string;

  private initialized = false;
  private tauri = inject(TauriService);
  private log = inject(LoggerService);
  private healthStore = inject(HealthStoreService);
  private changeListeners: Array<() => void> = [];
  private readyListeners: Array<() => void> = [];
  private restartListeners: Array<() => void> = [];
  private restartBeginListeners: Array<() => Promise<void>> = [];
  private restartFailedListeners: Array<() => void> = [];
  private restartAbandonedListeners: Array<() => void> = [];
  private failedListeners: Array<(error: string) => void> = [];
  private settledListeners: Array<() => void> = [];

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
   * Registers a callback invoked when switching -> ready. Returns unsubscribe.
   * @param cb - The callback to invoke on project ready.
   */
  onProjectReady(cb: () => void): () => void {
    this.readyListeners.push(cb);
    return () => {
      this.readyListeners = this.readyListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Fires on container-restart completion (distinct from plain ready) so the chat layer resumes
   * the live session across a model switch. Returns unsubscribe.
   * @param cb - The callback to invoke on restart completion.
   */
  onRestartComplete(cb: () => void): () => void {
    this.restartListeners.push(cb);
    return () => {
      this.restartListeners = this.restartListeners.filter((l) => l !== cb);
    };
  }

  /** Fires the restart-complete listeners (test seam + restart path). */
  notifyRestartComplete(): void {
    for (const cb of this.restartListeners) cb();
  }

  /**
   * Subscribe to fire (and be awaited) BEFORE a container restart begins.
   * @param cb - Listener invoked before restart; unsubscribe via the returned function.
   */
  onRestartBegin(cb: () => Promise<void>): () => void {
    this.restartBeginListeners.push(cb);
    return () => {
      this.restartBeginListeners = this.restartBeginListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Subscribe to a container restart that began and failed, so work held for it can go on.
   * @param cb - Listener invoked after the failure; unsubscribe via the returned function.
   */
  onRestartFailed(cb: () => void): () => void {
    this.restartFailedListeners.push(cb);
    return () => {
      this.restartFailedListeners = this.restartFailedListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Subscribe to a restart that began but left the claude container as it was, so an interrupted turn can resume.
   * @param cb - Listener invoked when the restart ended without recreating claude; unsubscribe via the returned function.
   */
  onRestartAbandoned(cb: () => void): () => void {
    this.restartAbandonedListeners.push(cb);
    return () => {
      this.restartAbandonedListeners = this.restartAbandonedListeners.filter((l) => l !== cb);
    };
  }

  /** Awaits all begin-callbacks; a failing pre-restart hook must not block the restart. */
  private async notifyRestartBegin(): Promise<void> {
    for (const cb of this.restartBeginListeners) {
      try {
        await cb();
      } catch {}
    }
  }

  /**
   * Registers a callback invoked when switching -> error. Returns unsubscribe.
   * @param cb - The callback to invoke with the error string.
   */
  onProjectFailed(cb: (error: string) => void): () => void {
    this.failedListeners.push(cb);
    return () => {
      this.failedListeners = this.failedListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Registers a callback invoked when switching -> ready|error. Returns unsubscribe.
   * @param cb - The callback to invoke on settled.
   */
  onProjectSettled(cb: () => void): () => void {
    this.settledListeners.push(cb);
    return () => {
      this.settledListeners = this.settledListeners.filter((l) => l !== cb);
    };
  }

  /** Idempotent init — registers Tauri listeners and loads initial project. */
  async init(): Promise<void> {
    if (this.initialized) return;
    this.initialized = true;
    await this.setupListeners();
    try {
      const result = await listProjects<ProjectList>(this.tauri);
      this.activeProject.set(result.active_project);
      this.projects = result.projects;

      const bundleStatus = await getBundleReconcileState<BundleReconcileStatus>(this.tauri);
      if (bundleStatus.in_progress) {
        this.setStatus('rebuilding');
        this.notifyChange();
      } else {
        await this.ensureContainersRunning();
      }
    } catch (err) {
      if (!this.tauri.isRunningInTauri()) {
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      this.setStatus('error');
      this.error = msg;
      this.log.error(`[ProjectStateService] init failed: ${msg}`);
      this.notifyChange();
    }
  }

  /** Re-fetch configured projects so cached metadata stays in sync after adds/renames/switches. */
  private async refreshProjectList(): Promise<void> {
    try {
      const refreshed = await listProjects<ProjectList>(this.tauri);
      this.projects = refreshed.projects;
      this.notifyChange();
    } catch {}
  }

  /** Resolves post-switch status via `get_auth_status` (no_provider vs ready vs auth_required). */
  private async resolveSwitchSucceededStatus(): Promise<void> {
    if (!this.activeProject()) return;
    try {
      const auth = await getAuthStatus<AuthStatusResponse>(this.tauri, {
        project: this.activeProject(),
      });
      this.setStatus(await this.readiness(this.activeProject() ?? '', auth));
    } catch (err) {
      this.setStatus('error');
      this.error = errorMessage(err);
    }
    this.notifyChange();
    if (this.status() === 'ready') {
      this.notifyReady();
    } else if (this.status() === 'error') {
      this.notifyFailed(this.error);
    }
    this.notifySettled();
  }

  /** Latch: exactly one container flow at a time (status alone is event-mutable). */
  private ensureInFlight = false;

  /** Checks OS prereqs, then verifies containers are running, starting them if not. */
  async ensureContainersRunning(): Promise<void> {
    if (this.status() === 'apply_required') {
      await this.recheckApplyRequired();
    } else if (!this.containerFlowBlocked()) {
      this.ensureInFlight = true;
      try {
        await this.ensureContainersRunningInner();
      } finally {
        this.ensureInFlight = false;
      }
    }
  }

  private containerFlowBlocked(): boolean {
    return (
      this.ensureInFlight ||
      this.status() === 'system_check' ||
      this.status() === 'checking' ||
      this.status() === 'starting' ||
      this.status() === 'auth_required'
    );
  }

  /** Body of [ensureContainersRunning]; only the latched wrapper may call it. */
  private async ensureContainersRunningInner(): Promise<void> {
    if (!this.activeProject()) {
      this.setStatus('error');
      this.error = 'No active project selected.';
      this.notifyChange();
      return;
    }

    this.setStatus('system_check');
    this.error = '';
    this.notifyChange();
    try {
      await runSystemCheck(this.tauri);
    } catch (err) {
      this.setStatus('check_failed');
      this.error = String(err);
      this.notifyChange();
      return;
    }

    this.setStatus('checking');
    this.notifyChange();
    try {
      const running = await checkContainersRunning<boolean>(this.tauri, {
        project: this.activeProject(),
      });
      if (!running) {
        this.setStatus('starting');
        this.notifyChange();
        await startContainers(this.tauri, { project: this.activeProject() });
      }
      const auth = await getAuthStatus<AuthStatusResponse>(this.tauri, {
        project: this.activeProject(),
      });
      const project = this.activeProject() ?? '';
      if (authStatusToProjectStatus(auth) === 'ready') {
        await this.waitForSystemHealthy();
      }
      this.setStatus(await this.readiness(project, auth));
    } catch (err) {
      const msg = errorMessage(err);
      if (msg.startsWith('System check failed:')) {
        this.setStatus('check_failed');
        this.errorKind = undefined;
      } else if (msg.startsWith(CLOUDSTORAGE_TCC_PREFIX)) {
        this.setStatus('error');
        this.errorKind = 'cloudstorage_tcc_required';
        const body = msg.slice(CLOUDSTORAGE_TCC_PREFIX.length);
        const pipeIdx = body.indexOf('|');
        if (pipeIdx >= 0) {
          this.failureProvider = cloudstorageProviderDisplayName(body.slice(0, pipeIdx));
          this.failureProjectDir = body.slice(pipeIdx + 1);
        }
      } else {
        this.setStatus('error');
        this.errorKind = undefined;
      }
      this.error = msg;
    }
    this.notifyChange();
    if (this.status() === 'ready') {
      this.notifyReady();
      this.notifySettled();
    } else if (this.status() === 'error' || this.status() === 'check_failed') {
      this.notifyFailed(this.error);
      this.notifySettled();
    } else if (this.status() === 'auth_required' || this.status() === 'apply_required') {
      this.notifySettled();
    }
  }

  private async readiness(
    project: string,
    auth: AuthStatusResponse
  ): Promise<AuthReadiness | 'apply_required'> {
    const outcome = await this.outcomeFor(project, auth);
    if (outcome.status === 'error') throw new Error(outcome.failure);
    return outcome.status;
  }

  private async outcomeFor(project: string, auth: AuthStatusResponse): Promise<ProviderOutcome> {
    const verdict = authStatusToProjectStatus(auth);
    return verdict === 'ready'
      ? providerOutcome(await this.readPlan(project))
      : { status: verdict, failure: '' };
  }

  private async readPlan(project: string): Promise<PendingPlan> {
    const { plan } = await getPendingChanges<PendingChanges>(this.tauri, { project });
    return plan;
  }

  private setStatus(next: ProjectStatus): void {
    this.statusWrites += 1;
    this.status.set(next);
  }

  /** Overridable in tests; production values come from the module constants. */
  healthGatePollMs = HEALTH_GATE_POLL_MS;
  healthGateTimeoutMs = HEALTH_GATE_TIMEOUT_MS;

  private async waitForSystemHealthy(): Promise<void> {
    const deadline = Date.now() + this.healthGateTimeoutMs;
    const project = this.activeProject() ?? '';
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

  /** Re-checks Claude auth status after user completes authentication; a result that lands after a project switch started is dropped. */
  async retryAuth(): Promise<void> {
    const project = this.activeProject();
    if (!project) return;
    const mark = this.settledMark(project);
    let outcome: ProviderOutcome;
    try {
      const auth = await getAuthStatus<AuthStatusResponse>(this.tauri, { project });
      if (authStatusToProjectStatus(auth) === 'ready' && this.isStillSettledOn(project, mark)) {
        await this.waitForSystemHealthy();
      }
      outcome = await this.outcomeFor(project, auth);
    } catch (err) {
      outcome = this.failedOutcome(err);
      this.log.error(`[ProjectStateService] retryAuth check failed: ${outcome.failure}`);
    }
    if (this.isStillSettledOn(project, mark)) this.commitProvider(outcome, true);
  }

  private failedOutcome(err: unknown): ProviderOutcome {
    return { status: 'error', failure: errorMessage(err) };
  }

  /**
   * Applies a pre-fetched auth status.
   * @param auth - The auth status response from the backend.
   */
  async applyAuthStatus(auth: AuthStatusResponse): Promise<void> {
    if (auth.oauth_sign_in === 'saved_unverified') return;
    const next = authStatusToProjectStatus(auth);
    const project = this.activeProject();
    if (next === 'ready') {
      if (project !== null && RECOVERABLE.includes(this.status())) {
        await this.settle(project, auth);
      }
    } else if (this.status() !== 'ready' && this.status() !== next) {
      this.setStatus(next);
      this.notifyChange();
    }
  }

  /**
   * Derives the chat status again from the backend after a provider was saved or changed.
   * @param project - the project whose provider changed
   */
  async refreshReadiness(project: string | null): Promise<void> {
    if (project !== null && REFRESHABLE.includes(this.status())) await this.settle(project, null);
  }

  private async settle(project: string, given: AuthStatusResponse | null): Promise<void> {
    const mark = this.settledMark(project);
    const stamp = this.statusWrites;
    let outcome: ProviderOutcome | null = null;
    try {
      const auth = given ?? (await getAuthStatus<AuthStatusResponse>(this.tauri, { project }));
      if (auth.oauth_sign_in !== 'saved_unverified') outcome = await this.outcomeFor(project, auth);
    } catch (err) {
      outcome = this.failedOutcome(err);
      this.log.error(`[ProjectStateService] readiness check failed: ${outcome.failure}`);
    }
    if (outcome !== null && this.isStillSettledOn(project, mark) && stamp === this.statusWrites) {
      this.commitProvider(outcome, false);
    }
  }

  private async recheckApplyRequired(): Promise<void> {
    const project = this.activeProject();
    if (project !== null && this.status() === 'apply_required') {
      await this.refreshReadiness(project);
    }
  }

  /**
   * Adopts a plan read while the chat waits for the provider to be applied.
   * @param project - the project the plan belongs to
   * @param plan - the plan the backend returned for it
   * @param stamp - what `statusStamp` returned when the read began
   */
  reconcileProviderApplied(project: string, plan: PendingPlan, stamp: number): void {
    if (
      this.status() === 'apply_required' &&
      this.isSettledOn(project) &&
      stamp === this.statusWrites
    ) {
      this.commitProvider(providerOutcome(plan), false);
    }
  }

  /** Counts the status writes so far; a read that began before a later write is stale. */
  statusStamp(): number {
    return this.statusWrites;
  }

  private commitProvider(outcome: ProviderOutcome, force: boolean): void {
    if (force || outcome.status !== this.status()) {
      this.setStatus(outcome.status);
      this.error = outcome.failure;
      this.notifyChange();
      if (outcome.status === 'ready') this.notifyReady();
      if (outcome.status === 'error') this.notifyFailed(outcome.failure);
      this.notifySettled();
    }
  }

  /** Force-sets status to no_provider, skipping the never-downgrade guard. */
  forceUnconfigured(): void {
    this.setStatus('no_provider');
    this.notifyChange();
  }

  /**
   * Retries container startup after a CloudStorage TCC (or other transient) error.
   * Resets error state and re-runs `ensureContainersRunning`.
   */
  async retry(): Promise<void> {
    this.errorKind = undefined;
    this.failureProvider = undefined;
    this.failureProjectDir = undefined;
    this.error = '';
    this.setStatus('loading');
    this.notifyChange();
    try {
      await retryBundleReconcile(this.tauri);
    } catch (err) {
      this.log.warn(`retry_bundle_reconcile failed: ${String(err)}`);
    }
    await this.ensureContainersRunning();
  }

  /** Dismisses the error banner, checking containers first. */
  async dismissError(): Promise<void> {
    let running: boolean | null = null;
    try {
      running = await checkContainersRunning<boolean>(this.tauri, {
        project: this.activeProject(),
      });
    } catch (err: unknown) {
      this.log.warn(`[ProjectStateService] check_containers_running failed: ${String(err)}`);
    }
    if (running === true) {
      await this.retryAuth();
    } else if (running === false) {
      this.error = STACK_STOPPED;
    }
    this.notifyChange();
  }

  /**
   * True while `project` is the active project and no switch runs, so work finishing for it still applies.
   * @param project - the project a late result or a save belongs to
   */
  isSettledOn(project: string | null): boolean {
    return project === this.activeProject() && this.status() !== 'switching';
  }

  /**
   * Marks the moment work for `project` begins: `null` unless the app is settled on it now.
   * @param project - the project the work belongs to
   */
  settledMark(project: string | null): number | null {
    return this.isSettledOn(project) ? this.switchesStarted : null;
  }

  /**
   * True while the app is settled on `project` and no switch has started since `mark` was taken, even one that failed back.
   * @param project - the project the work belongs to
   * @param mark - what `settledMark` returned when the work began
   */
  isStillSettledOn(project: string | null, mark: number | null): boolean {
    return mark === this.switchesStarted && this.isSettledOn(project);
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
    const mark = this.settledMark(project);
    if (project === null || mark === null || this.restarting) return 'skipped';
    this.restarting = true;
    this.restartError = '';
    this.notifyChange();
    const run = this.runApply(project, mark, expected, recreatesClaude);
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
    mark: number,
    expected: string | null,
    recreatesClaude: boolean
  ): Promise<ApplyChangesOutcome> {
    if (recreatesClaude) await this.notifyRestartBegin();
    const attempt = this.isStillSettledOn(project, mark)
      ? await this.attemptApply(project, expected)
      : SKIPPED_APPLY;
    const current = this.isStillSettledOn(project, mark);
    this.restarting = false;
    if (current) await this.settleApply(attempt, recreatesClaude);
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

  private async settleApply(attempt: ApplyAttempt, interrupted: boolean): Promise<void> {
    this.restartError = attempt.error;
    this.notifyChange();
    const recreated = attempt.applied.includes('claude');
    if (attempt.outcome === 'applied') {
      if (RECOVERABLE.includes(this.status())) {
        await this.retryAuth();
      } else {
        if (this.status() === 'ready') this.notifyReady();
        this.notifySettled();
      }
      if (recreated) this.notifyRestartComplete();
    }
    if (attempt.outcome !== 'applied') {
      for (const cb of this.restartFailedListeners) cb();
    }
    if (interrupted && !recreated && attempt.outcome !== 'failed') {
      for (const cb of this.restartAbandonedListeners) cb();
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
   * The ONLY way to switch projects from the frontend.
   * @param name - The project name to switch to.
   */
  async switchProject(name: string): Promise<void> {
    await switchProject(this.tauri, { name });
  }

  /**
   * The ONLY way to add projects from the frontend.
   * @param name - The project name.
   * @param dir - The project directory path.
   */
  async addProject(name: string, dir: string): Promise<void> {
    await addProject(this.tauri, { name, dir });
  }

  /**
   * The ONLY way to remove projects from the frontend.
   * @param name - The project to remove.
   */
  async removeProject(name: string): Promise<void> {
    await removeProject(this.tauri, { name });
    await this.refreshProjectList();
    this.notifySettled();
  }

  private async setupListeners(): Promise<void> {
    try {
      await this.tauri.listen<{ project: string }>('project_switch_started', (event) => {
        this.switchesStarted += 1;
        this.targetProject = event.payload.project;
        this.setStatus('switching');
        this.error = '';
        this.errorKind = undefined;
        this.failureProvider = undefined;
        this.failureProjectDir = undefined;
        this.restartError = '';
        this.notifyChange();
      });

      await this.tauri.listen<{ project: string }>('project_switch_succeeded', (event) => {
        this.activeProject.set(event.payload.project);
        this.targetProject = null;
        this.error = '';
        void this.resolveSwitchSucceededStatus();
        void this.refreshProjectList();
      });

      await this.tauri.listen<ProjectSwitchFailedPayload>('project_switch_failed', (event) => {
        this.activeProject.set(event.payload.project);
        this.targetProject = null;
        this.setStatus('error');
        this.error = event.payload.error;
        this.errorKind = event.payload.error_kind;
        this.failureProvider = event.payload.provider;
        this.failureProjectDir = event.payload.project_dir;
        this.notifyChange();
        this.notifyFailed(event.payload.error);
        this.notifySettled();
      });

      await this.tauri.listen<BundleReconcileStatus>('bundle_reconcile_status', (event) => {
        if (!event.payload.in_progress) void this.recheckApplyRequired();
        if (
          this.status() === 'switching' ||
          this.status() === 'starting' ||
          this.status() === 'checking' ||
          this.status() === 'system_check' ||
          this.status() === 'check_failed' ||
          this.status() === 'loading' ||
          this.status() === 'auth_required' ||
          this.status() === 'apply_required'
        ) {
          return;
        }
        if (event.payload.in_progress) {
          this.setStatus('rebuilding');
          this.error = '';
          this.notifyChange();
        } else if (event.payload.last_error) {
          this.setStatus('error');
          this.error = event.payload.last_error;
          this.notifyChange();
        } else {
          if (this.status() === 'rebuilding') {
            this.ensureContainersRunning();
          }
        }
      });
    } catch {}
  }

  private notifyChange(): void {
    for (const cb of this.changeListeners) cb();
  }

  private notifyReady(): void {
    for (const cb of this.readyListeners) cb();
  }

  private notifyFailed(error: string): void {
    for (const cb of this.failedListeners) cb(error);
  }

  private notifySettled(): void {
    for (const cb of this.settledListeners) cb();
  }
}

interface ProviderOutcome {
  status: AuthReadiness | 'apply_required' | 'error';
  failure: string;
}

function providerOutcome(plan: PendingPlan): ProviderOutcome {
  let outcome: ProviderOutcome = { status: 'ready', failure: '' };
  if (!plan.stack_running) {
    outcome = { status: 'error', failure: STACK_STOPPED };
  } else if (plan.provider_pending) {
    outcome = { status: 'apply_required', failure: '' };
  }
  return outcome;
}

function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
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
