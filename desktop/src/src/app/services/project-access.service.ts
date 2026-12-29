import { Injectable, inject, signal } from '@angular/core';
import type { AccessSettingsView } from '../models/access';
import { LoggerService } from './logger.service';
import { getAccessSettings } from './tauri-commands.generated';
import { TauriService } from './tauri.service';

/** Read-only state of the projects. */
@Injectable({ providedIn: 'root' })
export class ProjectAccessService {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly readOnly = signal<ReadonlyMap<string, boolean>>(new Map());

  /**
   * Whether a project is read-only.
   * @param project - The project name.
   */
  isReadOnly(project: string): boolean {
    return this.readOnly().get(project) ?? false;
  }

  /**
   * Reads the access settings of a project again.
   * @param project - The project name.
   */
  async refresh(project: string): Promise<void> {
    try {
      const view = await getAccessSettings<AccessSettingsView>(this.tauri, { project });
      if (view) this.record(project, view.read_only);
    } catch (err: unknown) {
      this.log.warn(`[project-access] get_access_settings failed: ${String(err)}`);
    }
  }

  /**
   * Stores the read-only state of a project.
   * @param project - The project name.
   * @param readOnly - Whether the project is read-only.
   */
  record(project: string, readOnly: boolean): void {
    this.readOnly.update((known) => new Map(known).set(project, readOnly));
  }
}
