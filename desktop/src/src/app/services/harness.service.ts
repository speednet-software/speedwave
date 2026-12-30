import { Injectable, computed, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import { getHarnessInfo } from './tauri-commands.generated';
import {
  UNKNOWN_HARNESS_NAME,
  type HarnessCapabilities,
  type HarnessInfo,
} from '../models/harness';

/** Display name and capabilities of the harness, read once from `get_harness_info`. */
@Injectable({ providedIn: 'root' })
export class HarnessService {
  private readonly tauri = inject(TauriService);
  private readonly info = signal<HarnessInfo | null>(null);

  readonly name = computed(() => this.info()?.name ?? UNKNOWN_HARNESS_NAME);

  constructor() {
    void this.load();
  }

  /**
   * Whether the harness reports a capability.
   * @param capability - The capability to look up.
   */
  reports(capability: keyof HarnessCapabilities): boolean {
    const info = this.info();
    return info === null || info.capabilities[capability];
  }

  private async load(): Promise<void> {
    try {
      const info = await getHarnessInfo<HarnessInfo | undefined>(this.tauri);
      if (info?.capabilities) this.info.set(info);
    } catch {}
  }
}
