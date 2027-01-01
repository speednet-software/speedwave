import { Injectable, inject, signal } from '@angular/core';
import { TauriService } from './tauri.service';
import { getChatSessionInfo, getContextUsage, getPlanUsage } from './tauri-commands.generated';
import { LoggerService } from './logger.service';
import { ChatEventCursor } from './chat-event-cursor.service';
import type { EventNumber } from '../models/chat-cards';
import {
  CLAUDE_SESSION_INFO_EVENT,
  type ClaudeContextUsage,
  type ClaudePlanUsage,
  type ClaudeSessionInfo,
  type ClaudeSessionInfoEvent,
  type ClaudeSessionInfoState,
} from '../models/claude-control';

const UNAVAILABLE: ClaudeSessionInfoState = { state: 'unavailable' };

/**
 * Transport to the live chat session's Claude Code control channel: session info pushed at
 * spawn, plan and context usage on demand. Every failure degrades to "no data".
 */
@Injectable({ providedIn: 'root' })
export class ClaudeControlService {
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly cursor = inject(ChatEventCursor);
  private readonly states = signal<ReadonlyMap<string, ClaudeSessionInfoState>>(new Map());
  private readonly pushes = new Map<string, number>();

  /** Subscribes to the backend's session-info event. */
  constructor() {
    void this.listen();
  }

  private async listen(): Promise<void> {
    try {
      await this.tauri.listen<ClaudeSessionInfoEvent & EventNumber>(
        CLAUDE_SESSION_INFO_EVENT,
        (event) => {
          const { project, tab_id, status, seq } = event.payload;
          if (this.cursor.isStale(tab_id, seq)) return;
          this.pushes.set(project, this.pushCount(project) + 1);
          this.apply(project, status);
        }
      );
    } catch {}
  }

  private pushCount(project: string): number {
    return this.pushes.get(project) ?? 0;
  }

  private apply(project: string, status: ClaudeSessionInfoState): void {
    const next = new Map(this.states());
    next.set(project, status);
    this.states.set(next);
  }

  /**
   * Count of the session-info states applied for a project so far; pass it to `seedSessionInfo`.
   * @param project - Project the chat session belongs to.
   */
  sessionInfoMark(project: string): number {
    return this.pushCount(project);
  }

  /**
   * Takes the session-info state from a snapshot, unless a newer one arrived since `mark`.
   * @param project - Project the chat session belongs to.
   * @param status - State of the session info.
   * @param mark - `sessionInfoMark` read before the snapshot was loaded.
   */
  seedSessionInfo(project: string, status: ClaudeSessionInfoState, mark: number): void {
    if (this.pushCount(project) !== mark) return;
    this.pushes.set(project, mark + 1);
    this.apply(project, status);
  }

  /**
   * Session-info state of a project (signal read); `unavailable` until the backend reports one.
   * @param project - Project the chat session belongs to.
   */
  sessionInfoState(project: string): ClaudeSessionInfoState {
    return this.states().get(project) ?? UNAVAILABLE;
  }

  /**
   * Parsed `initialize` result of a project's session (signal read), or `null` when not ready.
   * @param project - Project the chat session belongs to.
   */
  sessionInfo(project: string): ClaudeSessionInfo | null {
    const status = this.sessionInfoState(project);
    return status.state === 'ready' ? status.info : null;
  }

  /**
   * Pulls the current session-info state, for a consumer created after the event fired; an event
   * that arrives while the pull runs is newer, so the pulled state is then dropped.
   * @param project - Project the chat session belongs to.
   */
  async refreshSessionInfo(project: string): Promise<void> {
    const pushed = this.pushCount(project);
    try {
      const status = await getChatSessionInfo<ClaudeSessionInfoState>(this.tauri, {
        project,
      });
      if (this.pushCount(project) === pushed) this.apply(project, status);
    } catch (e: unknown) {
      this.log.debug(`get_chat_session_info failed: ${describe(e)}`);
    }
  }

  /**
   * Plan usage windows behind Claude Code's `/usage`; `null` on any failure.
   * @param project - Project the chat session belongs to.
   */
  async planUsage(project: string): Promise<ClaudePlanUsage | null> {
    try {
      return await getPlanUsage<ClaudePlanUsage>(this.tauri, { project });
    } catch (e: unknown) {
      this.log.debug(`get_plan_usage failed: ${describe(e)}`);
      return null;
    }
  }

  /**
   * Context usage behind Claude Code's `/context` for one tab's session; `null` on any failure.
   * @param project - Project the chat session belongs to.
   * @param tabId - Tab whose session answers.
   */
  async contextUsage(project: string, tabId: string): Promise<ClaudeContextUsage | null> {
    try {
      return await getContextUsage<ClaudeContextUsage>(this.tauri, { project, tabId });
    } catch (e: unknown) {
      this.log.debug(`get_context_usage failed: ${describe(e)}`);
      return null;
    }
  }
}

function describe(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
