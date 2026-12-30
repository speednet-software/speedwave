import { Injectable, computed, inject, signal } from '@angular/core';
import { getPendingChanges } from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import { ProjectStateService } from './project-state.service';
import { TauriService } from './tauri.service';
import type { PendingChanges, PendingPlan } from '../models/pending-changes';

const STALE_PLAN_NOTICE =
  'The settings changed after this list was made. The list is refreshed: review it and apply again.';

interface HeldPlan {
  project: string;
  value: PendingChanges;
}

/** Pending changes of the project in the Projects view, else of the default project. */
@Injectable({ providedIn: 'root' })
export class PendingChangesService {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly projectState = inject(ProjectStateService);

  private readonly heldSignal = signal<HeldPlan | null>(null);
  private readonly staleProject = signal<string | null>(null);
  private readonly followed = signal<string | null>(null);
  private reads = 0;

  readonly shown = computed(() => this.followed() ?? this.projectState.defaultProject());

  readonly pending = computed(() => {
    const held = this.heldSignal();
    return held !== null && held.project === this.shown() ? held.value : null;
  });
  readonly staleNotice = computed(() => {
    const project = this.staleProject();
    return project !== null && project === this.shown() ? STALE_PLAN_NOTICE : null;
  });
  readonly applying = computed(() => this.projectState.restarting);
  readonly canApply = computed(() => {
    const status = this.projectState.statusOf(this.shown());
    return (
      this.pending()?.plan.stack_running === true &&
      !this.projectState.restarting &&
      (status === 'ready' ||
        status === 'auth_required' ||
        status === 'no_provider' ||
        status === 'apply_required')
    );
  });

  constructor() {
    this.projectState.onProjectSettled(() => void this.refresh());
    this.projectState.onRestartFailed(() => void this.refresh());
  }

  /**
   * Shows the plan of a project instead of the default project's.
   * @param project - the project the Projects view selects
   */
  follow(project: string): void {
    this.followed.set(project);
  }

  /**
   * Goes back to the default project's plan when the project is the one followed.
   * @param project - the project the Projects view stops selecting
   */
  unfollow(project: string): void {
    if (this.followed() === project) this.followed.set(null);
  }

  /**
   * Reads the plan of a project again.
   * @param project - the project to read, the shown project when omitted
   */
  async refresh(project: string | null = this.shown()): Promise<void> {
    if (project !== this.shown()) return;
    const read = ++this.reads;
    this.staleProject.set(null);
    if (project === null) {
      this.heldSignal.set(null);
    } else {
      await this.read(project, read);
    }
  }

  /** Applies the plan on screen. */
  async apply(): Promise<void> {
    const project = this.shown();
    const plan = this.pending()?.plan;
    if (project === null || !plan || !this.canApply()) return;
    this.staleProject.set(null);
    const outcome = await this.projectState.applyChanges(project, plan.id, recreatesClaude(plan));
    if (outcome === 'stale') this.staleProject.set(project);
  }

  private async read(project: string, read: number): Promise<void> {
    try {
      const stamp = this.projectState.statusStamp(project);
      const value = await getPendingChanges<PendingChanges>(this.tauri, { project });
      if (read === this.reads && project === this.shown()) {
        this.heldSignal.set({ project, value });
        this.projectState.reconcileProviderApplied(project, value.plan, stamp);
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      this.log.warn(`[PendingChangesService] get_pending_changes failed: ${msg}`);
    }
  }
}

function recreatesClaude(plan: PendingPlan): boolean {
  return plan.services.some((s) => s.service === 'claude' && s.restart_needed !== null);
}
