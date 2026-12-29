import { Injectable, signal } from '@angular/core';
import type { SystemHealthReport } from '../models/health';

/** SSOT for the latest system health report. */
@Injectable({ providedIn: 'root' })
export class HealthStoreService {
  /** Latest health report; `null` until the first fetch lands. */
  readonly health = signal<SystemHealthReport | null>(null);
  readonly mdmApplied = signal<string[]>([]);

  /**
   * Keeps the fields an apply reported until the person dismisses them.
   * @param report Health report that may carry the fields of an applied change.
   */
  latchMdmApplied(report: SystemHealthReport): void {
    const fields = report.mdm_applied;
    if (fields.length > 0) this.mdmApplied.set(fields);
  }

  /** Clears the latched fields. */
  dismissMdmApplied(): void {
    this.mdmApplied.set([]);
  }
}
