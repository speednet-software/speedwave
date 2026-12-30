import { Injectable, computed, inject, signal } from '@angular/core';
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
  reorderProjects,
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
  | 'stopped'
  | 'error';

/** Start state of one project. */
export interface ProjectStart {
  status: ProjectStatus;
  error: string;
  errorKind?: 'cloudstorage_tcc_required';
  failureProvider?: string;
  failureProjectDir?: string;
  failedStep: ProjectStatus | null;
}

export const START_PROGRESS_LABEL: Partial<Record<ProjectStatus, string>> = {
  checking: 'Checking containers...',
  starting: 'Starting containers...',
  rebuilding: 'Rebuilding container images...',
};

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

const STACK_STOPPED = 'Containers are not running. Click Retry to start them.';

const RECOVERABLE: ProjectStatus[] = ['auth_required', 'no_provider', 'apply_required'];
const REFRESHABLE: ProjectStatus[] = ['ready', ...RECOVERABLE];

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

/** Start state, project lists and container lifecycle. */
@Injectable({ providedIn: 'root' })
export class ProjectStateService {
  readonly defaultProject = signal<string | null>(null);
  readonly projects = signal<readonly ProjectEntry[]>([]);
  readonly bootProject = signal<string | null>(null);
  private readonly starts = signal<ReadonlyMap<string, ProjectStart>>(new Map());
  private readonly statusWrites = new Map<string, number>();
  readonly status = computed(() => this.statusOf(this.bootProject()));
  private markLoaded: () => void = () => undefined;
  private readonly loaded = new Promise<void>((resolve) => (this.markLoaded = resolve));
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
   * The restart of a project that is still settling.
   * @param project - The project name.
   */
  restartInFlightOf(project: string): Promise<void> | null {
    return this.restartProject === project ? this.restartInFlight : null;
  }

  /** Error text of the boot project. */
  get error(): string {
    return this.startOf(this.bootProject()).error;
  }

  /** Error kind of the boot project. */
  get errorKind(): ProjectStart['errorKind'] {
    return this.startOf(this.bootProject()).errorKind;
  }

  /** CloudStorage provider of the boot project failure. */
  get failureProvider(): string | undefined {
    return this.startOf(this.bootProject()).failureProvider;
  }

  /** Project directory of the boot project failure. */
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
   * Registers a callback invoked when a project becomes ready.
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
   * Registers a callback invoked when a project's start fails.
   * @param cb - The callback to invoke with the error string and the project.
   */
  onProjectFailed(cb: (error: string, project: string) => void): () => void {
    this.failedListeners.push(cb);
    return () => {
      this.failedListeners = this.failedListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Registers a callback invoked when a project settles.
   * @param cb - The callback to invoke on settled.
   */
  onProjectSettled(cb: (project: string | null) => void): () => void {
    this.settledListeners.push(cb);
    return () => {
      this.settledListeners = this.settledListeners.filter((l) => l !== cb);
    };
  }

  /**
   * Registers a listener for a removed project.
   * @param cb - The listener.
   */
  onProjectRemoved(cb: (project: string) => void): () => void {
    this.removedListeners.push(cb);
    return () => {
      this.removedListeners = this.removedListeners.filter((l) => l !== cb);
    };
  }

  /** Resolves once the project list is read, reading it first when nothing has. */
  async whenLoaded(): Promise<void> {
    void this.init();
    await this.loaded;
  }

  /** Loads the projects and starts the default project. */
  async init(): Promise<void> {
    if (this.initialized) return;
    this.initialized = true;
    await this.setupListeners();
    try {
      const result = await listProjects<ProjectList>(this.tauri);
      this.projects.set(result.projects);
      this.defaultProject.set(result.default_project);
      this.bootProject.set(result.default_project);
      this.markLoaded();

      const bundleStatus = await getBundleReconcileState<BundleReconcileStatus>(this.tauri);
      if (bundleStatus.in_progress && result.default_project) {
        this.setStatus(result.default_project, 'rebuilding');
        this.notifyChange();
      } else {
        await this.ensureContainersRunning();
      }
    } catch (err) {
      this.markLoaded();
      if (!this.tauri.isRunningInTauri()) {
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      this.failStart(this.bootProject() ?? '', msg);
      this.log.error(`[ProjectStateService] init failed: ${msg}`);
      this.notifyChange();
    }
  }

  private readonly ensureInFlight = new Set<string>();

  /**
   * Starts a project whose stack is stopped or that nothing started yet.
   * @param project - The project name.
   */
  async ensureStarted(project: string): Promise<void> {
    const status = this.statusOf(project);
    const neverStarted = status === 'loading' && project !== this.bootProject();
    if (status === 'stopped' || neverStarted) await this.ensureContainersRunning(project);
  }

  /**
   * Records that the stack of a project is down, so the next tab opened in it starts it.
   * @param project - The project name.
   */
  markStopped(project: string): void {
    this.setStatus(project, 'stopped');
    this.notifyChange();
  }

  /**
   * Applies a pre-fetched auth status.
   * @param project - The project the status belongs to.
   * @param auth - The auth status response from the backend.
   */
  async applyAuthStatus(project: string, auth: AuthStatusResponse): Promise<void> {
    const current = this.statusOf(project);
    const neverStarted = !this.starts().has(project);
    if (auth.oauth_sign_in === 'saved_unverified' || current === 'stopped' || neverStarted) return;
    const next = authStatusToProjectStatus(auth);
    if (next === 'ready') {
      if (RECOVERABLE.includes(current)) await this.settle(project, auth);
    } else if (current !== 'ready' && current !== next) {
      this.setStatus(project, next);
      this.notifyChange();
    }
  }

  /**
   * Derives the chat status again from the backend after a provider was saved or changed.
   * @param project - the project whose provider changed
   */
  async refreshReadiness(project: string | null): Promise<void> {
    if (project !== null && REFRESHABLE.includes(this.statusOf(project))) {
      await this.settle(project, null);
    }
  }

  /**
   * Adopts a plan read while the chat waits for the provider to be applied.
   * @param project - the project the plan belongs to
   * @param plan - the plan the backend returned for it
   * @param stamp - what `statusStamp` returned when the read began
   */
  reconcileProviderApplied(project: string, plan: PendingPlan, stamp: number): void {
    if (this.statusOf(project) === 'apply_required' && stamp === this.statusStamp(project)) {
      this.commitProvider(project, providerOutcome(plan), false);
    }
  }

  /**
   * Counts the status writes of a project so far; a read that began before a later write is stale.
   * @param project - the project name
   */
  statusStamp(project: string): number {
    return this.statusWrites.get(project) ?? 0;
  }

  /**
   * Marks a project as having no provider.
   * @param project - The project name.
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

  /** Overridable in tests; production values come from the module constants. */
  healthGatePollMs = HEALTH_GATE_POLL_MS;
  healthGateTimeoutMs = HEALTH_GATE_TIMEOUT_MS;

  /**
   * Marks a project as the default.
   * @param name - The project name.
   */
  async makeDefault(name: string): Promise<void> {
    await setDefaultProject(this.tauri, { name });
    this.defaultProject.set(name);
    this.notifyChange();
  }

  /**
   * Stores the order of the registered projects.
   * @param names - Every registered project name, once, in the new order.
   */
  async reorder(names: readonly string[]): Promise<void> {
    await reorderProjects(this.tauri, { names });
    const byName = new Map(this.projects().map((p) => [p.name, p]));
    this.projects.set(names.flatMap((name) => byName.get(name) ?? []));
    this.notifyChange();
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

  private async settleApply(
    project: string,
    attempt: ApplyAttempt,
    interrupted: boolean
  ): Promise<void> {
    this.restartError = attempt.error;
    this.notifyChange();
    const recreated = attempt.applied.includes('claude');
    if (attempt.outcome === 'applied') {
      if (RECOVERABLE.includes(this.statusOf(project))) {
        await this.retryAuth(project);
      } else {
        if (this.statusOf(project) === 'ready') this.notifyReady(project);
        this.notifySettled(project);
      }
      if (recreated) this.notifyRestartComplete(project);
    }
    if (attempt.outcome !== 'applied') {
      for (const cb of this.restartFailedListeners) cb(project);
    }
    if (interrupted && !recreated && attempt.outcome !== 'failed') {
      for (const cb of this.restartAbandonedListeners) cb(project);
    }
  }

  /**
   * Checks the auth status of a project again.
   * @param project - The project name.
   */
  async retryAuth(project: string): Promise<void> {
    const stamp = this.statusStamp(project);
    let outcome: ProviderOutcome;
    try {
      const auth = await getAuthStatus<AuthStatusResponse>(this.tauri, { project });
      if (authStatusToProjectStatus(auth) === 'ready') await this.waitForSystemHealthy(project);
      outcome = await this.outcomeFor(project, auth);
    } catch (err) {
      outcome = failedOutcome(err);
      this.log.error(`[ProjectStateService] retryAuth check failed: ${outcome.failure}`);
    }
    if (stamp === this.statusStamp(project)) this.commitProvider(project, outcome, true);
    else this.notifySettled(project);
  }

  /**
   * Runs the restart-complete listeners.
   * @param project - The project name.
   */
  notifyRestartComplete(project: string): void {
    for (const cb of this.restartListeners) cb(project);
  }

  private async notifyRestartBegin(project: string): Promise<void> {
    for (const cb of this.restartBeginListeners) {
      try {
        await cb(project);
      } catch {}
    }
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

  private async invalidateSlash(project: string): Promise<void> {
    try {
      await invalidateSlashCache(this.tauri, { projectId: project });
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      this.log.warn(`[ProjectStateService] invalidate_slash_cache failed: ${msg}`);
    }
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
    this.setStatus(name, 'stopped');
    await this.reloadProjects();
    for (const cb of this.removedListeners) cb(name);
    this.notifySettled(null);
  }

  /** Reads the project list and the default project again. */
  async reloadProjects(): Promise<void> {
    try {
      const refreshed = await listProjects<ProjectList>(this.tauri);
      this.projects.set(refreshed.projects);
      this.defaultProject.set(refreshed.default_project);
      this.notifyChange();
    } catch {}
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
    if (!status.in_progress) void this.recheckApplyRequired(project);
    const current = this.statusOf(project);
    const untouched =
      current === 'starting' ||
      current === 'checking' ||
      current === 'system_check' ||
      current === 'check_failed' ||
      current === 'loading' ||
      current === 'stopped' ||
      current === 'auth_required' ||
      current === 'apply_required';
    if (untouched) return;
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

  /**
   * Marks the start of a project as failed.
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

  /**
   * Brings the containers of a project up.
   * @param project - The project name.
   */
  async ensureContainersRunning(project: string | null = this.bootProject()): Promise<void> {
    if (project === null) return;
    if (this.statusOf(project) === 'apply_required') {
      await this.recheckApplyRequired(project);
    } else if (!this.containerFlowBlocked(project)) {
      this.ensureInFlight.add(project);
      try {
        await this.ensureContainersRunningInner(project);
      } finally {
        this.ensureInFlight.delete(project);
      }
    }
  }

  private async recheckApplyRequired(project: string): Promise<void> {
    if (this.statusOf(project) === 'apply_required') await this.refreshReadiness(project);
  }

  private async settle(project: string, given: AuthStatusResponse | null): Promise<void> {
    const stamp = this.statusStamp(project);
    let outcome: ProviderOutcome | null = null;
    try {
      const auth = given ?? (await getAuthStatus<AuthStatusResponse>(this.tauri, { project }));
      if (auth.oauth_sign_in !== 'saved_unverified') outcome = await this.outcomeFor(project, auth);
    } catch (err) {
      outcome = failedOutcome(err);
      this.log.error(`[ProjectStateService] readiness check failed: ${outcome.failure}`);
    }
    if (outcome !== null && stamp === this.statusStamp(project)) {
      this.commitProvider(project, outcome, false);
    }
  }

  private commitProvider(project: string, outcome: ProviderOutcome, force: boolean): void {
    if (force || outcome.status !== this.statusOf(project)) {
      if (outcome.status === 'error') {
        this.failStart(project, outcome.failure);
      } else {
        this.setStatus(project, outcome.status);
      }
      this.notifyChange();
      if (outcome.status === 'ready') this.notifyReady(project);
      if (outcome.status === 'error') this.notifyFailed(outcome.failure, project);
      this.notifySettled(project);
    }
  }

  private containerFlowBlocked(project: string): boolean {
    const status = this.statusOf(project);
    return (
      this.ensureInFlight.has(project) ||
      status === 'system_check' ||
      status === 'checking' ||
      status === 'starting' ||
      status === 'auth_required'
    );
  }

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
      if (authStatusToProjectStatus(auth) === 'ready') {
        await this.waitForSystemHealthy(project);
      }
      this.setStatus(project, await this.readiness(project, auth));
    } catch (err) {
      this.recordStartFailure(project, errorMessage(err));
    }
    this.notifyChange();
    this.announceStartResult(project);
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

  private stepBeingRun(project: string): ProjectStatus | null {
    const { status, failedStep } = this.startOf(project);
    return status === 'error' || status === 'check_failed' ? failedStep : status;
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

  /**
   * Sets the start status of a project.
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

  private writeStart(project: string, next: ProjectStart): void {
    const map = new Map(this.starts());
    map.set(project, next);
    this.statusWrites.set(project, this.statusStamp(project) + 1);
    this.starts.set(map);
  }

  private announceStartResult(project: string): void {
    const status = this.statusOf(project);
    if (status === 'ready') {
      this.notifyReady(project);
      this.notifySettled(project);
    } else if (status === 'error' || status === 'check_failed') {
      this.notifyFailed(this.startOf(project).error, project);
      this.notifySettled(project);
    } else if (status === 'auth_required' || status === 'apply_required') {
      this.notifySettled(project);
    }
  }

  /**
   * Start status of a project.
   * @param project - The project name.
   */
  statusOf(project: string | null): ProjectStatus {
    return this.startOf(project).status;
  }

  /**
   * Start state of a project.
   * @param project - The project name.
   */
  startOf(project: string | null): ProjectStart {
    return (project !== null && this.starts().get(project)) || NOT_STARTED;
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

function failedOutcome(err: unknown): ProviderOutcome {
  return { status: 'error', failure: errorMessage(err) };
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
