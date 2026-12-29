import { Injectable, OnDestroy, WritableSignal, inject, signal, type Signal } from '@angular/core';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { TauriService } from './tauri.service';
import { pluginBridgeGetCredentials, pluginBridgeGetStatus } from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import type { PluginBridgeCredentials, PluginBridgeStatus } from '../models/plugin';

interface BridgeEventPayload {
  project: string;
  slug: string;
  kind:
    'slot_occupied' | 'paired' | 'disconnected' | 'pair_busy' | 'evicted_older' | 'pending_timeout';
}

/** Tracks host-bridge plugin status via snapshot plus live `plugin_bridge_event` updates. */
@Injectable({ providedIn: 'root' })
export class PluginBridgeService implements OnDestroy {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly statuses = new Map<string, WritableSignal<PluginBridgeStatus | null>>();
  private unlisten: UnlistenFn | null = null;
  private listening = false;
  private pendingListen: Promise<void> | null = null;

  /**
   * Reactive status for a plugin's bridge in one project. `null` until first refresh.
   * @param project - Project the bridge belongs to.
   * @param slug - Plugin slug to track.
   */
  status(project: string, slug: string): Signal<PluginBridgeStatus | null> {
    return this.getOrCreateSig(project, slug).asReadonly();
  }

  /**
   * Fetches a fresh snapshot and subscribes to live events on first call.
   * @param project - Project the bridge belongs to.
   * @param slug - Plugin slug to refresh.
   */
  async refresh(project: string, slug: string): Promise<void> {
    await this.ensureListening();
    const snapshot = await pluginBridgeGetStatus<PluginBridgeStatus>(this.tauri, {
      project,
      slug,
    });
    this.getOrCreateSig(project, slug).set(snapshot);
  }

  /**
   * Fetches the plugin's bridge URL and auth token from the backend.
   * @param project - Project the bridge belongs to.
   * @param slug - Plugin slug to query.
   */
  async credentials(project: string, slug: string): Promise<PluginBridgeCredentials> {
    await this.ensureListening();
    return pluginBridgeGetCredentials<PluginBridgeCredentials>(this.tauri, { project, slug });
  }

  /** Releases the Tauri event subscription when the service is torn down. */
  ngOnDestroy(): void {
    this.unlisten?.();
    this.unlisten = null;
    this.listening = false;
    this.pendingListen = null;
  }

  private getOrCreateSig(project: string, slug: string): WritableSignal<PluginBridgeStatus | null> {
    const key = JSON.stringify([project, slug]);
    let sig = this.statuses.get(key);
    if (!sig) {
      sig = signal<PluginBridgeStatus | null>(null);
      this.statuses.set(key, sig);
    }
    return sig;
  }

  private ensureListening(): Promise<void> {
    if (this.listening) return Promise.resolve();
    if (this.pendingListen) return this.pendingListen;
    this.pendingListen = this.tauri
      .listen<BridgeEventPayload>('plugin_bridge_event', ({ payload }) => this.applyEvent(payload))
      .then((fn) => {
        this.unlisten = fn;
        this.listening = true;
      })
      .catch((err) => {
        this.log.error(
          `PluginBridgeService: failed to subscribe to plugin_bridge_event: ${String(err)}`
        );
        this.pendingListen = null;
      });
    return this.pendingListen;
  }

  private applyEvent(payload: BridgeEventPayload): void {
    const sig = this.statuses.get(JSON.stringify([payload.project, payload.slug]));
    if (!sig) {
      this.log.warn(
        `PluginBridgeService: dropped ${payload.kind} for unknown slug ${payload.slug} of project ${payload.project}`
      );
      return;
    }
    const current = sig();
    if (!current || !current.running) return;
    switch (payload.kind) {
      case 'paired':
        sig.set({ ...current, paired: true, partner_connected: true });
        return;
      case 'slot_occupied':
        sig.set({ ...current, partner_connected: true });
        return;
      case 'disconnected':
        sig.set({ ...current, paired: false, partner_connected: false });
        return;
      default:
        this.log.warn(
          `PluginBridgeService: bridge ${payload.slug} of project ${payload.project} ${payload.kind}`
        );
        return;
    }
  }
}
