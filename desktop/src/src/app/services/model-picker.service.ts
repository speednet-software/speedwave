import { Injectable, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import { listModelPicker } from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import { AnthropicModelsService } from './anthropic-models.service';
import {
  canonicalModelId,
  withoutOneMillionSuffix,
  type ModelPicker,
  type ModelPickerRow,
} from '../models/model-picker';

/** Model id that stands for the row Claude Code reports as its default. */
export const DEFAULT_ALIAS = 'default';

/**
 * Anthropic model picker rows per project (`list_model_picker`) and the one display-label
 * function shared by the picker, the composer pill, message metadata and the `/model` chip.
 */
@Injectable({ providedIn: 'root' })
export class ModelPickerService {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly models = inject(AnthropicModelsService);
  private readonly pickers = signal<ReadonlyMap<string, ReadonlyMap<string, ModelPicker>>>(
    new Map()
  );

  /** Loads the catalog the labels are keyed by. */
  constructor() {
    void this.models.list();
  }

  /**
   * Last fetched picker of a configuration (signal read), or `null` before the first fetch.
   * @param project - Project of the configuration.
   * @param configurationId - Configuration the rows belong to.
   */
  picker(project: string, configurationId: string): ModelPicker | null {
    return this.pickers().get(project)?.get(configurationId) ?? null;
  }

  /**
   * Re-reads the rows and returns the rows held afterwards: a session that has not reported its
   * models yet (`null` from the backend) and a failed call both keep the previous rows.
   * @param project - Project of the configuration.
   * @param configurationId - Configuration the tab's session runs on.
   * @param tabId - Tab whose session answers.
   */
  async refresh(
    project: string,
    configurationId: string,
    tabId: string
  ): Promise<ModelPicker | null> {
    try {
      const picker = await listModelPicker<ModelPicker | null>(this.tauri, {
        project,
        tabId,
      });
      if (picker) {
        const ofProject = new Map(this.pickers().get(project));
        ofProject.set(configurationId, picker);
        this.pickers.set(new Map(this.pickers()).set(project, ofProject));
      }
    } catch (e: unknown) {
      this.log.warn(`list_model_picker failed: ${e instanceof Error ? e.message : String(e)}`);
    }
    return this.picker(project, configurationId);
  }

  /**
   * Row the given wire, pinned or observed model id belongs to (signal read).
   * @param project - Project of the configuration.
   * @param configurationId - Configuration whose rows are searched.
   * @param modelId - Any spelling of the model id, or the `default` alias.
   */
  rowFor(project: string, configurationId: string, modelId: string): ModelPickerRow | null {
    return rowNamed(this.picker(project, configurationId)?.rows ?? [], modelId);
  }

  /**
   * User-visible name of a model: the catalog family, else Claude Code's cleaned display name,
   * else the id without the `claude-` prefix, snapshot date and 1M suffix (signal read).
   * @param modelId - Any spelling of the model id; non-Anthropic ids pass through.
   * @param project - Project whose picker rows may name a model the catalog lacks.
   */
  label(modelId: string, project: string | null): string {
    if (!modelId) return '';
    if (modelId === DEFAULT_ALIAS) {
      const row = this.rowOfAny(project, modelId);
      return row ? this.label(row.id, project) : DEFAULT_ALIAS;
    }
    const family = this.models.familyLabelFor(modelId);
    if (family) return family;
    const named = this.rowOfAny(project, modelId)?.display_name;
    if (named) return named;
    if (!modelId.trim().startsWith('claude-')) return withoutOneMillionSuffix(modelId);
    return canonicalModelId(modelId)
      .replace(/^claude-/, '')
      .replace(/-(\d+)-(\d+)$/, '-$1.$2');
  }

  private rowOfAny(project: string | null, modelId: string): ModelPickerRow | null {
    const held = project ? this.pickers().get(project)?.values() : undefined;
    return rowNamed(
      [...(held ?? [])].flatMap((picker) => picker.rows),
      modelId
    );
  }
}

function rowNamed(rows: readonly ModelPickerRow[], modelId: string): ModelPickerRow | null {
  const id = canonicalModelId(modelId);
  const named = rows.find((r) => (modelId === DEFAULT_ALIAS ? r.is_default : r.id === id));
  return named ?? null;
}
