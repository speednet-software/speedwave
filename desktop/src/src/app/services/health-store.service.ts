import { Injectable, signal } from '@angular/core';
import type { HealthReport } from '../models/health';

/** SSOT for the latest health snapshot. */
@Injectable({ providedIn: 'root' })
export class HealthStoreService {
  /** Latest health report; `null` until the first fetch lands. */
  readonly health = signal<HealthReport | null>(null);
  /** Fields of the last applied change from the organization; empty until one lands or is dismissed. */
  readonly mdmApplied = signal<string[]>([]);

  /**
   * Keeps the fields an apply reported until the person dismisses them.
   * @param report Health report that may carry the fields of an applied change.
   */
  latchMdmApplied(report: HealthReport): void {
    const fields = report.mdm_applied ?? [];
    if (fields.length > 0) this.mdmApplied.set(fields);
  }

  /** Clears the latched fields. */
  dismissMdmApplied(): void {
    this.mdmApplied.set([]);
  }
}
