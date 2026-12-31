import { Injectable, OnDestroy, inject } from '@angular/core';
import { TauriService } from '../../services/tauri.service';
import { getAuthStatus } from '../../services/tauri-commands.generated';
import { WINDOW_FOCUSED_EVENT } from '../../services/window-focus.service';
import type { AuthStatusResponse, OauthSignIn } from '../../services/project-state.service';

/** Anthropic sign-in verdict as shown by the UI, including the not-yet-loaded state. */
export type SignInDisplay = OauthSignIn | 'pending';

/** Host callbacks for the watcher — read live on every tick/probe. */
export interface OauthWatchContext {
  /** Current active project; re-read after the probe to drop stale results. */
  activeProject(): string | null;
  /** Number of the newest status request; re-read after the probe to drop one older than it. */
  latestStatusRequest(): number;
  /** Verdict last applied to the tile; 'pending' before the first load resolves. */
  lastKnown(): SignInDisplay;
  /** False makes a poll tick skip its IPC probe (e.g. non-Anthropic card active). */
  shouldProbe(): boolean;
  /** Fired exactly once per detected external login (none→verified edge). */
  onLoginDetected(): Promise<void>;
  /** Fired when the probed verdict changed but wasn't a login edge — refreshes the tile. */
  onVerdict(project: string, status: AuthStatusResponse): void;
}

/**
 * Detects an external-terminal OAuth login (no frontend callback): a bounded
 * poll plus a window-focus probe fire `onLoginDetected` on the none→verified edge.
 */
@Injectable()
export class OauthCompletionWatcher implements OnDestroy {
  /** Poll cadence; get_auth_status also nudges container readiness, so not too tight. */
  static readonly POLL_MS = 1500;
  /** Cap the poll lifetime (~5 min): a login not done by then needs a re-open. */
  static readonly MAX_TICKS = 200;

  private tauri = inject(TauriService);
  private context: OauthWatchContext | null = null;
  private poll: ReturnType<typeof setInterval> | null = null;
  /** Remaining ticks before the poll self-expires (bounds the IPC/log churn). */
  private ticksLeft = 0;
  /** True while a probe is in flight; blocks overlapping ticks (single edge fire). */
  private checkInFlight = false;
  private unlistenFocus: (() => void) | null = null;
  private focusWatchRequested = false;
  private destroyed = false;

  /**
   * Binds the host context. Call before `startPoll`/`watchWindowFocus`.
   * @param context - Live host callbacks (project, auth state, login handler).
   */
  attach(context: OauthWatchContext): void {
    this.context = context;
  }

  /** (Re)starts the completion poll; self-expires after `MAX_TICKS`. */
  startPoll(): void {
    if (this.destroyed) return;
    this.stopPoll();
    this.ticksLeft = OauthCompletionWatcher.MAX_TICKS;
    this.poll = setInterval(() => {
      const ctx = this.context;
      if (!ctx || ctx.lastKnown() === 'verified' || this.ticksLeft-- <= 0) {
        this.stopPoll();
        return;
      }
      if (!ctx.shouldProbe()) return;
      void this.checkNow();
    }, OauthCompletionWatcher.POLL_MS);
  }

  /** Stops the completion poll (idempotent). */
  stopPoll(): void {
    if (this.poll !== null) {
      clearInterval(this.poll);
      this.poll = null;
    }
  }

  /** True while the completion poll is running. */
  isPolling(): boolean {
    return this.poll !== null;
  }

  /** Registers the window-focus probe — forces a check past interval throttling. */
  watchWindowFocus(): void {
    if (this.focusWatchRequested) return;
    this.focusWatchRequested = true;
    this.tauri
      .listen(WINDOW_FOCUSED_EVENT, () => void this.checkNow())
      .then((unlisten) => {
        if (this.destroyed) {
          unlisten();
          return;
        }
        this.unlistenFocus = unlisten;
      })
      .catch(() => {});
  }

  /**
   * One probe: fires `onLoginDetected` on the none→verified edge, else
   * `onVerdict` for any other verdict change (in-flight + stale-result guarded).
   */
  async checkNow(): Promise<void> {
    const ctx = this.context;
    const project = ctx?.activeProject();
    if (!ctx || !project || this.checkInFlight) return;
    this.checkInFlight = true;
    const request = ctx.latestStatusRequest();
    try {
      const status = await getAuthStatus<AuthStatusResponse>(this.tauri, { project });
      if (
        this.destroyed ||
        ctx.activeProject() !== project ||
        ctx.latestStatusRequest() !== request
      )
        return;
      const observed: OauthSignIn =
        status.oauth_sign_in ?? (status.oauth_authenticated ? 'verified' : 'none');
      const known = ctx.lastKnown();
      if (observed === 'verified' && known === 'none') {
        this.stopPoll();
        await ctx.onLoginDetected();
      } else if (observed !== known) {
        ctx.onVerdict(project, status);
      }
    } catch {
    } finally {
      this.checkInFlight = false;
    }
  }

  /** Tears down the poll and the focus listener (idempotent). */
  destroy(): void {
    this.destroyed = true;
    this.stopPoll();
    if (this.unlistenFocus) {
      this.unlistenFocus();
      this.unlistenFocus = null;
    }
  }

  /** DI-driven teardown (component-scoped provider) — delegates to `destroy`. */
  ngOnDestroy(): void {
    this.destroy();
  }
}
