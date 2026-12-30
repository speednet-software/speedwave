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
import { PendingChangesService } from './pending-changes.service';
import type { SystemHealthReport } from '../models/health';

export const HEALTH_REFRESH_INTERVAL_MS = 5000;

/** Polls `get_system_health`, exposes the latest report as a signal and runs the stack operations. */
@Injectable({ providedIn: 'root' })
export class SystemHealthService implements OnDestroy {
  private readonly tauri = inject(TauriService);
  private readonly projectState = inject(ProjectStateService);
  private readonly log = inject(LoggerService);
  private readonly store = inject(HealthStoreService);
  private readonly pendingChanges = inject(PendingChangesService);

  readonly health = this.store.health;

  private timer: ReturnType<typeof setInterval> | null = null;
  private unsubProjectSettled: (() => void) | null = null;
  private lastSerialised = '';
  private started = false;
  private current: Promise<void> | null = null;
  private followUp: Promise<void> | null = null;

  /** Starts the polling loop on first call; returns the initial fetch promise. */
  ensurePolling(): Promise<void> {
    if (this.started) return Promise.resolve();
    this.started = true;
    this.timer = setInterval(() => void this.refresh(), HEALTH_REFRESH_INTERVAL_MS);
    this.unsubProjectSettled = this.projectState.onProjectSettled(() => {
      void this.refresh();
    });
    return this.refresh();
  }

  /**
   * Recreates one service from the current settings.
   * @param project - Project name.
   * @param service - Compose service name.
   */
  async restartService(project: string, service: string): Promise<void> {
    await this.run(project, () => restartService<void>(this.tauri, { project, service }));
  }

  /**
   * Stops one service and keeps its container.
   * @param project - Project name.
   * @param service - Compose service name.
   */
  async stopService(project: string, service: string): Promise<void> {
    await this.run(project, () => stopService<void>(this.tauri, { project, service }));
  }

  /**
   * Starts the stack of a project.
   * @param project - Project name.
   */
  async startProject(project: string): Promise<void> {
    await this.run(project, () => startProject<void>(this.tauri, { project }));
    await this.followStart(project);
  }

  /**
   * Stops every container of a project and keeps them.
   * @param project - Project name.
   */
  async stopProject(project: string): Promise<void> {
    await this.run(project, async () => {
      await stopProject<void>(this.tauri, { project });
      this.projectState.markStopped(project);
    });
  }

  /**
   * Recreates every service of a project from the current settings.
   * @param project - Project name.
   */
  async restartProject(project: string): Promise<void> {
    await this.run(project, () => restartProject<void>(this.tauri, { project }));
    await this.followStart(project);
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

  private async followStart(project: string): Promise<void> {
    if (this.projectState.statusOf(project) === 'stopped') {
      await this.projectState.ensureStarted(project);
    }
  }

  private async run(project: string, operation: () => Promise<void>): Promise<void> {
    try {
      await operation();
    } finally {
      await this.refresh();
      await this.pendingChanges.refresh(project);
    }
  }

  /**
   * Reads the report; calls made during a read share one follow-up read.
   */
  refresh(): Promise<void> {
    return (
      this.followUp ??
      (this.current === null ? this.start() : (this.followUp = this.afterCurrent()))
    );
  }

  private afterCurrent(): Promise<void> {
    return (this.current ?? Promise.resolve()).then(() => this.start());
  }

  private start(): Promise<void> {
    this.followUp = null;
    const read: Promise<void> = this.readOnce().finally(() => {
      if (this.current === read) this.current = null;
    });
    this.current = read;
    return read;
  }

  private async readOnce(): Promise<void> {
    try {
      const report = await getSystemHealth<SystemHealthReport>(this.tauri, {});
      this.apply(report);
    } catch (err) {
      if (this.tauri.isRunningInTauri()) {
        this.log.debug(`[SystemHealth] get_system_health failed: ${String(err)}`);
      }
    }
  }

  private apply(report: SystemHealthReport | undefined): void {
    if (!isReport(report)) return;
    this.store.latchMdmApplied(report);
    const serialised = JSON.stringify(report);
    if (serialised !== this.lastSerialised) {
      this.lastSerialised = serialised;
      this.health.set(report);
    }
  }
}

function isReport(report: SystemHealthReport | undefined): report is SystemHealthReport {
  return !!report && typeof report === 'object' && 'vm' in report && 'host' in report;
}
