import { Injectable, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import { getFeatureFlags, setFeatureFlag } from './tauri-commands.generated';
import {
  ALL_OFF,
  FEATURE_FLAGS_CHANGED_EVENT,
  type FeatureFlag,
  type FeatureFlags,
} from '../models/feature-flags';

/**
 * Feature flags (ADR-058): seeds from `get_feature_flags`, follows `feature-flags-changed`;
 * UI gates on `enabled(flag)`. Every flag is off outside Tauri (e.g. Vitest).
 */
@Injectable({ providedIn: 'root' })
export class FeatureFlagsService {
  private readonly tauri = inject(TauriService);
  private readonly state = signal<FeatureFlags>(ALL_OFF);

  /** Seeds the state from `get_feature_flags` and subscribes to `feature-flags-changed`. */
  constructor() {
    void this.init();
  }

  /**
   * Reads one flag; inside a template or computed it tracks the flag map.
   * @param flag - The flag to read.
   * @returns Whether the flag is on.
   */
  enabled(flag: FeatureFlag): boolean {
    return this.state()[flag];
  }

  /**
   * Persists one flag through the backend and shows the new state at once.
   * @param flag - The flag to change.
   * @param enabled - The new state.
   * @returns Resolves when the backend has saved the flag; rejects with its error.
   */
  async set(flag: FeatureFlag, enabled: boolean): Promise<void> {
    await setFeatureFlag(this.tauri, { flag, enabled });
    this.state.update((flags) => ({ ...flags, [flag]: enabled }));
  }

  private async init(): Promise<void> {
    await this.refresh();
    try {
      await this.tauri.listen<FeatureFlags>(FEATURE_FLAGS_CHANGED_EVENT, (event) => {
        this.state.update((current) => ({ ...current, ...event.payload }));
      });
    } catch {}
  }

  private async refresh(): Promise<void> {
    try {
      const flags = await getFeatureFlags<Partial<FeatureFlags> | undefined>(this.tauri);
      this.state.update((current) => ({ ...current, ...flags }));
    } catch {}
  }
}
