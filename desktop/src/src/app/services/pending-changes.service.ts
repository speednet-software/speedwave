import { Injectable, computed, inject, signal } from '@angular/core';
import { getPendingChanges } from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import { ProjectStateService } from './project-state.service';
import { TauriService } from './tauri.service';
import type { PendingChanges } from '../models/pending-changes';

const STALE_PLAN_NOTICE =
  'The settings changed after this list was made. The list is refreshed: review it and apply again.';

/** Pending changes of the active project: the plan, the last failed apply and the apply itself. */
@Injectable({ providedIn: 'root' })
export class PendingChangesService {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly projectState = inject(ProjectStateService);

  private readonly pendingSignal = signal<PendingChanges | null>(null);
  private readonly staleNoticeSignal = signal(false);

  readonly pending = this.pendingSignal.asReadonly();
  readonly staleNotice = computed(() => (this.staleNoticeSignal() ? STALE_PLAN_NOTICE : null));
  readonly applying = computed(() => this.projectState.restarting);

  constructor() {
    this.projectState.onRestartComplete(() => void this.refresh());
    this.projectState.onRestartFailed(() => void this.refresh());
  }

  /**
   * Reads the plan of `project` again; a plan that arrives after the app moved to another project is dropped.
   * @param project - the project whose settings changed, the active project when omitted
   */
  async refresh(project: string | null = this.projectState.activeProject()): Promise<void> {
    if (project === null) {
      this.pendingSignal.set(null);
    } else {
      try {
        const next = await getPendingChanges<PendingChanges>(this.tauri, { project });
        if (project === this.projectState.activeProject()) this.pendingSignal.set(next);
      } catch (err: unknown) {
        const msg = err instanceof Error ? err.message : String(err);
        this.log.warn(`[PendingChangesService] get_pending_changes failed: ${msg}`);
      }
    }
  }

  /** Applies the plan on screen; a stale plan raises the notice and the plan is read again. */
  async apply(): Promise<void> {
    const project = this.projectState.activeProject();
    const plan = this.pendingSignal()?.plan;
    if (project === null || !plan) return;
    this.staleNoticeSignal.set(false);
    const outcome = await this.projectState.applyChanges(project, plan.id);
    if (outcome === 'stale') this.staleNoticeSignal.set(true);
  }
}
