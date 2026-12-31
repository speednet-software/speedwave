import { Injectable, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import { discoverLlmModels } from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import type { DiscoverResult, DiscoveredModel } from '../models/llm';

interface DiscoveryRefresh {
  models: DiscoveredModel[];
  fresh: boolean;
}

/** Models last discovered for each provider. */
@Injectable({ providedIn: 'root' })
export class DiscoveredModelsService {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly held = signal<ReadonlyMap<string, DiscoveredModel[]>>(new Map());

  /**
   * Models last discovered for a provider.
   * @param project - Project the provider is configured in.
   * @param provider - Discovery provider name, `openrouter` or `local`.
   * @param baseUrl - Probed base URL, empty for OpenRouter.
   */
  cached(project: string, provider: string, baseUrl: string): DiscoveredModel[] | null {
    return this.held().get(cacheKey(project, provider, baseUrl)) ?? null;
  }

  /**
   * Probes a provider.
   * @param project - Project the provider is configured in.
   * @param provider - Discovery provider name, `openrouter` or `local`.
   * @param baseUrl - Base URL to probe, empty for OpenRouter.
   * @returns The models held afterwards, or `null` when the probe failed with none held.
   */
  async refresh(
    project: string,
    provider: string,
    baseUrl: string
  ): Promise<DiscoveryRefresh | null> {
    try {
      const res = await discoverLlmModels<DiscoverResult>(this.tauri, {
        args: { provider, baseUrl, project },
      });
      const models = res?.models ?? [];
      const next = new Map(this.held());
      next.set(cacheKey(project, provider, baseUrl), models);
      this.held.set(next);
      return { models, fresh: true };
    } catch (e: unknown) {
      this.log.warn(`discover_llm_models failed: ${e instanceof Error ? e.message : String(e)}`);
      const kept = this.cached(project, provider, baseUrl);
      return kept?.length ? { models: kept, fresh: false } : null;
    }
  }
}

function cacheKey(project: string, provider: string, baseUrl: string): string {
  return `${project}|${provider}|${baseUrl}`;
}
