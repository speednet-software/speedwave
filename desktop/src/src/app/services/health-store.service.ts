import { Injectable, signal } from '@angular/core';
import type { SystemHealthReport } from '../models/health';

/** SSOT for the latest system health report. */
@Injectable({ providedIn: 'root' })
export class HealthStoreService {
  /** Latest system health report; `null` until the first fetch lands. */
  readonly health = signal<SystemHealthReport | null>(null);
}
