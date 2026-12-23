import { DestroyRef, Injectable, computed, inject, signal } from '@angular/core';
import { TauriService } from '../../services/tauri.service';
import { invalidateSlashCache, listSlashCommands } from '../../services/tauri-commands.generated';
import { LoggerService } from '../../services/logger.service';
import { ProjectStateService } from '../../services/project-state.service';
import type { SlashCommand } from '../../models/slash';

/**
 * True when `text` trimmed is `/` (slash-menu trigger). Mirrors Rust SSOT `speedwave_runtime::slash::is_bare_slash`.
 * @param text - Raw composer text to test.
 */
export function isBareSlash(text: string): boolean {
  return text.trim() === '/';
}

/**
 * True when `text` is blank or is the bare slash-menu trigger. Mirrors Rust SSOT
 * `chat.rs::is_blank_or_slash_only` (Rust side operates on wire blocks, not raw text).
 * @param text - Raw composer text to test.
 */
export function isBlankOrSlashOnly(text: string): boolean {
  return text.trim().length === 0 || isBareSlash(text);
}

const CONTROL_COMMAND_RE = /^\/(model|effort) +(\S+)$/;
const RENAME_COMMAND_RE = /^\/rename \s*\S/;

/**
 * True for `/model <id>`, `/effort <level>` or `/rename <name>` (any non-empty name, spaces included).
 * Mirrors the Rust SSOT `speedwave_runtime::slash::parse_control_command`: a literal space after the command, never `\s+`.
 * @param text - Raw composer text to test.
 */
export function isControlShaped(text: string): boolean {
  const trimmed = text.trim();
  return CONTROL_COMMAND_RE.test(trimmed) || RENAME_COMMAND_RE.test(trimmed);
}

/** Indicates whether the discovery came from Claude Code or could not run. */
export type DiscoverySource = 'Init' | 'Unavailable';

/** Full discovery result, mirrored from Rust `SlashDiscovery`. */
export interface SlashDiscovery {
  readonly commands: readonly SlashCommand[];
  readonly source: DiscoverySource;
  readonly reason?: string | null;
}

/**
 * Bridges the slash-menu UI with the Tauri backend, holding discovery in signals.
 * Never throws — failures degrade to an empty list with `source = null`.
 */
@Injectable({ providedIn: 'root' })
export class SlashService {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);

  private readonly discovered = signal<readonly SlashCommand[]>([]);
  private readonly sessionLists = signal<ReadonlyMap<string, readonly SlashCommand[]>>(new Map());
  private readonly activeSession = signal<string | null>(null);
  private readonly sessionList = computed(() => {
    const key = this.activeSession();
    return key === null ? undefined : this.sessionLists().get(key);
  });

  readonly commands = computed<readonly SlashCommand[]>(
    () => this.sessionList() ?? this.discovered()
  );
  readonly discovering = signal<boolean>(false);
  readonly source = signal<DiscoverySource | null>(null);
  readonly error = signal<string | null>(null);
  readonly unavailable = computed(
    () => this.source() === 'Unavailable' && this.sessionList() === undefined
  );
  readonly unavailableReason = signal<string | null>(null);

  readonly isLoadingEmpty = computed(() => this.discovering() && this.commands().length === 0);

  private inFlight: Promise<void> | null = null;
  private inFlightProjectId: string | null = null;

  /** Refreshes the active project once per project-ready event, for the app's lifetime. */
  constructor() {
    const projectState = inject(ProjectStateService);
    const unsubscribe = projectState.onProjectReady(() => {
      const id = projectState.activeProject();
      if (id) void this.refresh(id);
    });
    inject(DestroyRef).onDestroy(unsubscribe);
  }

  /**
   * Chooses the session whose init list the picker shows.
   * @param sessionKey - Chat tab id, or null when no session is shown.
   */
  setActiveSession(sessionKey: string | null): void {
    this.activeSession.set(sessionKey);
  }

  /**
   * Stores the list a session's init reported, replacing the one from its earlier init.
   * @param sessionKey - Chat tab id the init came from.
   * @param commands - Commands the init reported, already filtered.
   */
  setSessionCommands(sessionKey: string, commands: readonly SlashCommand[]): void {
    this.sessionLists.update((lists) => new Map(lists).set(sessionKey, commands));
  }

  /**
   * Drops a session's init list so the picker falls back to discovery.
   * @param sessionKey - Chat tab id whose list to drop.
   */
  clearSession(sessionKey: string): void {
    this.sessionLists.update((lists) => {
      const next = new Map(lists);
      next.delete(sessionKey);
      return next;
    });
  }

  /**
   * Fetches the slash-command list and updates the signals; never throws.
   * A concurrent call for the SAME project while one is already in flight
   * is a no-op that awaits the same result. A call for a DIFFERENT project
   * starts its own fetch — the stale one's result is dropped on resolve
   * (mirrors model-selector's `summaryProjectId` pattern).
   * @param projectId - Project name used by Tauri to find the container.
   */
  async refresh(projectId: string): Promise<void> {
    if (!projectId) {
      this.discovered.set([]);
      this.source.set(null);
      this.unavailableReason.set(null);
      this.error.set(null);
      return;
    }
    if (this.inFlight && this.inFlightProjectId === projectId) {
      return this.inFlight;
    }
    this.inFlightProjectId = projectId;
    this.inFlight = this.doRefresh(projectId).finally(() => {
      if (this.inFlightProjectId === projectId) {
        this.inFlight = null;
        this.inFlightProjectId = null;
      }
    });
    return this.inFlight;
  }

  private async doRefresh(projectId: string): Promise<void> {
    this.discovering.set(true);
    this.error.set(null);
    try {
      const result = await listSlashCommands<SlashDiscovery>(this.tauri, {
        projectId,
      });
      if (this.inFlightProjectId !== projectId) return;
      this.discovered.set(result.commands);
      this.source.set(result.source);
      this.unavailableReason.set(result.reason ?? null);
    } catch (err) {
      if (this.inFlightProjectId !== projectId) return;
      this.source.set(null);
      this.unavailableReason.set(null);
      this.error.set(String(err));
    } finally {
      if (this.inFlightProjectId === projectId) {
        this.discovering.set(false);
      }
    }
  }

  /**
   * Invalidates the backend slash-command cache for a project.
   * @param projectId - Project name whose cache to invalidate.
   */
  async invalidate(projectId: string): Promise<void> {
    if (!projectId) return;
    try {
      await invalidateSlashCache(this.tauri, { projectId });
    } catch (err) {
      this.log.warn(`[SlashService] invalidate_slash_cache failed: ${String(err)}`);
    }
  }
}
