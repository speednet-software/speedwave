import { Injectable, OnDestroy, inject } from '@angular/core';
import { TauriService } from './tauri.service';
import {
  getSystemHealth,
  restartProject,
  restartService,
  startProject,
  stopProject,
  stopService,
} from './tauri-commands.generated';
import { ProjectStateService } from './project-state.service';
import { LoggerService } from './logger.service';
import { HealthStoreService } from './health-store.service';
import type { SystemHealthReport } from '../models/health';

/** How often the polling loop refreshes the health snapshot. */
export const HEALTH_REFRESH_INTERVAL_MS = 5000;

/** Polls `get_system_health`, exposes the latest report as a signal and runs the stack operations. */
@Injectable({ providedIn: 'root' })
export class SystemHealthService implements OnDestroy {
  private readonly tauri = inject(TauriService);
  private readonly projectState = inject(ProjectStateService);
  private readonly log = inject(LoggerService);
  private readonly store = inject(HealthStoreService);

  /** Latest health report (SSOT in HealthStoreService); `null` until the first fetch lands. */
  readonly health = this.store.health;

  private timer: ReturnType<typeof setInterval> | null = null;
  private unsubProjectSettled: (() => void) | null = null;
  private lastSerialised = '';
  private started = false;

  /** Starts the polling loop on first call; returns the initial fetch promise. */
  ensurePolling(): Promise<void> {
    if (this.started) return Promise.resolve();
    this.started = true;
    const initial = this.refresh();
    this.timer = setInterval(() => void this.refresh(), HEALTH_REFRESH_INTERVAL_MS);
    this.unsubProjectSettled = this.projectState.onProjectSettled(() => {
      void this.refresh();
    });
    return initial;
  }

  /** Force a fetch outside the regular cadence (e.g. after an operation or a retry). */
  async refresh(): Promise<void> {
    try {
      const report = await getSystemHealth<SystemHealthReport>(this.tauri, {});
      if (!report || typeof report !== 'object' || !('vm' in report) || !('host' in report)) {
        return;
      }
      const serialised = JSON.stringify(report);
      if (serialised === this.lastSerialised) return;
      this.lastSerialised = serialised;
      this.health.set(report);
    } catch (err) {
      if (this.tauri.isRunningInTauri()) {
        this.log.debug(`[SystemHealth] get_system_health failed: ${String(err)}`);
      }
    }
  }

  /**
   * Recreates one service from the current settings.
   * @param project - Project name.
   * @param service - Compose service name.
   */
  async restartService(project: string, service: string): Promise<void> {
    await this.run(() => restartService<void>(this.tauri, { project, service }));
  }

  /**
   * Stops one service and keeps its container.
   * @param project - Project name.
   * @param service - Compose service name.
   */
  async stopService(project: string, service: string): Promise<void> {
    await this.run(() => stopService<void>(this.tauri, { project, service }));
  }

  /**
   * Starts the stack of a project.
   * @param project - Project name.
   */
  async startProject(project: string): Promise<void> {
    await this.run(() => startProject<void>(this.tauri, { project }));
  }

  /**
   * Stops every container of a project and keeps them.
   * @param project - Project name.
   */
  async stopProject(project: string): Promise<void> {
    await this.run(() => stopProject<void>(this.tauri, { project }));
  }

  /**
   * Recreates every service of a project from the current settings.
   * @param project - Project name.
   */
  async restartProject(project: string): Promise<void> {
    await this.run(() => restartProject<void>(this.tauri, { project }));
  }

  /** Cancels the polling timer and the project-settled subscription. */
  ngOnDestroy(): void {
    if (this.timer !== null) {
      clearInterval(this.timer);
      this.timer = null;
    }
    if (this.unsubProjectSettled) {
      this.unsubProjectSettled();
      this.unsubProjectSettled = null;
    }
    this.started = false;
  }

  private async run(operation: () => Promise<void>): Promise<void> {
    try {
      await operation();
    } finally {
      await this.refresh();
    }
  }
}
