import { Injectable, inject, signal, type WritableSignal } from '@angular/core';
import { ClaudeControlService } from './claude-control.service';
import type { ClaudePlanUsage } from '../models/claude-control';
import type { RateLimitInfo } from '../models/chat';
import { planLimitsFrom, type PlanLimits } from '../models/plan-limits';

/**
 * Plan usage limits per configuration, read from Claude Code's `get_usage` on demand (never on a
 * timer) and kept across conversations; `rate_limit_event` is only a warning signal.
 */
@Injectable({ providedIn: 'root' })
export class PlanUsageService {
  private readonly control = inject(ClaudeControlService);
  private readonly usage = signal<ReadonlyMap<string, ClaudePlanUsage>>(new Map());
  private readonly signals = signal<ReadonlyMap<string, RateLimitInfo>>(new Map());
  private readonly inflight = new Map<string, Promise<void>>();

  /**
   * Limits worth showing at `nowMs` (signal read); `null` when Claude Code reports none.
   * @param project - Project of the configuration.
   * @param configurationId - The subscription.
   * @param nowMs - Current time; windows that have reset since the last read are dropped.
   */
  limits(project: string, configurationId: string, nowMs: number): PlanLimits | null {
    return planLimitsFrom(this.usage().get(keyOf(project, configurationId)) ?? null, nowMs);
  }

  /**
   * Latest `rate_limit_event` of the subscription (signal read): a warning or rejected status signal.
   * @param project - Project of the configuration.
   * @param configurationId - The subscription.
   */
  lastSignal(project: string, configurationId: string): RateLimitInfo | null {
    return this.signals().get(keyOf(project, configurationId)) ?? null;
  }

  /**
   * Re-reads `get_usage`; concurrent calls share one request, and a failed read keeps the limits.
   * @param project - Project of the configuration.
   * @param configurationId - The subscription.
   * @param tabId - Tab whose session answers.
   */
  refresh(project: string, configurationId: string, tabId: string): Promise<void> {
    const key = keyOf(project, configurationId);
    const pending = this.inflight.get(key);
    if (pending) return pending;
    const request = this.control
      .planUsage(project, tabId)
      .then((usage) => {
        if (usage && this.inflight.get(key) === request) this.store(this.usage, key, usage);
      })
      .finally(() => {
        if (this.inflight.get(key) === request) this.inflight.delete(key);
      });
    this.inflight.set(key, request);
    return request;
  }

  /**
   * Keeps a `rate_limit_event` as the status signal of the subscription and re-reads the limits.
   * @param project - Project of the configuration.
   * @param configurationId - The subscription.
   * @param tabId - Tab of the session that emitted the event.
   * @param info - Parsed event; its utilization may be absent.
   */
  recordSignal(project: string, configurationId: string, tabId: string, info: RateLimitInfo): void {
    this.store(this.signals, keyOf(project, configurationId), info);
    void this.refresh(project, configurationId, tabId);
  }

  /**
   * Forgets the limits of an account that signed in or out.
   * @param project - Project of the configuration.
   * @param configurationId - The subscription.
   */
  drop(project: string, configurationId: string): void {
    const key = keyOf(project, configurationId);
    this.inflight.delete(key);
    this.forget(this.usage, key);
    this.forget(this.signals, key);
  }

  private store<T>(target: WritableSignal<ReadonlyMap<string, T>>, key: string, value: T): void {
    target.set(new Map(target()).set(key, value));
  }

  private forget<T>(target: WritableSignal<ReadonlyMap<string, T>>, key: string): void {
    const next = new Map(target());
    if (next.delete(key)) target.set(next);
  }
}

function keyOf(project: string, configurationId: string): string {
  return `${project}|${configurationId}`;
}
