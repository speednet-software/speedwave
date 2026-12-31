import { Injectable, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import { listLlmPairs } from './tauri-commands.generated';
import type { HarnessChoice } from '../models/llm-configuration';

/** The harness and model choices of each project, read from the backend. */
@Injectable({ providedIn: 'root' })
export class LlmPairsService {
  private readonly tauri = inject(TauriService);
  private readonly byProject = signal<Record<string, HarnessChoice[]>>({});

  /**
   * Choices last loaded for a project.
   * @param project - project name.
   * @returns the harnesses with their models or the reason they are unavailable.
   */
  choices(project: string): HarnessChoice[] {
    return this.byProject()[project] ?? [];
  }

  /**
   * Reads the choices of a project again.
   * @param project - project name.
   */
  async load(project: string): Promise<void> {
    const choices = await listLlmPairs<HarnessChoice[]>(this.tauri, { project });
    this.byProject.update((all) => ({ ...all, [project]: choices }));
  }
}
