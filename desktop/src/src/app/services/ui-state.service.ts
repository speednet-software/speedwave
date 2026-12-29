import { Injectable, signal, type Signal } from '@angular/core';

const DEFAULT_SWITCHER_TOP_PX = 48;
const SWITCHER_GAP_PX = 4;

/** SSOT for transient UI state shared across shell/chat views (sidebar, memory, palette, project switcher toggles). */
@Injectable({ providedIn: 'root' })
export class UiStateService {
  private readonly sidebarOpenSignal = signal<boolean>(false);
  private readonly memoryOpenSignal = signal<boolean>(false);
  private readonly paletteOpenSignal = signal<boolean>(false);
  private readonly projectSwitcherOpenSignal = signal<boolean>(false);
  private readonly projectSwitcherTopSignal = signal<number>(DEFAULT_SWITCHER_TOP_PX);
  private readonly restartRequestedSignal = signal<number>(0);
  private readonly findRequestedSignal = signal<number>(0);
  private readonly newTabMenuRequestedSignal = signal<number>(0);

  /** Read-only signal reflecting the conversations sidebar drawer's open state. */
  readonly sidebarOpen: Signal<boolean> = this.sidebarOpenSignal.asReadonly();

  /** Read-only signal reflecting the memory panel drawer's open state. */
  readonly memoryOpen: Signal<boolean> = this.memoryOpenSignal.asReadonly();

  /** Read-only signal reflecting the command palette modal's open state (⌘K). */
  readonly paletteOpen: Signal<boolean> = this.paletteOpenSignal.asReadonly();

  /** Read-only signal reflecting the project switcher dropdown's open state. */
  readonly projectSwitcherOpen: Signal<boolean> = this.projectSwitcherOpenSignal.asReadonly();

  /** Viewport y of the top edge of the project switcher dropdown. */
  readonly projectSwitcherTop: Signal<number> = this.projectSwitcherTopSignal.asReadonly();

  /**
   * Shell-to-chat restart channel: a counter bumped by {@link requestRestart}, which `ChatComponent`
   * turns into the same `newConversation()` path the header's plus button uses.
   */
  readonly restartRequested: Signal<number> = this.restartRequestedSignal.asReadonly();

  /**
   * Shell-to-chat find channel: a counter bumped by {@link requestFind} (⌘F), which `ChatComponent`
   * turns into opening the active tab's find bar.
   */
  readonly findRequested: Signal<number> = this.findRequestedSignal.asReadonly();

  /**
   * Shell-to-tab-strip channel: a counter bumped by {@link requestNewTabMenu} (⌘⇧N), which the
   * chat tab strip turns into opening its project list for a new tab.
   */
  readonly newTabMenuRequested: Signal<number> = this.newTabMenuRequestedSignal.asReadonly();

  /** Flips the conversations sidebar drawer; closes the memory drawer first (shared left-edge anchor). */
  toggleSidebar(): void {
    this.sidebarOpenSignal.update((open) => {
      const next = !open;
      if (next) this.memoryOpenSignal.set(false);
      return next;
    });
  }

  /** Flips the memory panel drawer; closes the conversations drawer first (shared left-edge anchor). */
  toggleMemory(): void {
    this.memoryOpenSignal.update((open) => {
      const next = !open;
      if (next) this.sidebarOpenSignal.set(false);
      return next;
    });
  }

  /** Flips the command palette modal between open and closed. ⌘K binds here. */
  togglePalette(): void {
    this.paletteOpenSignal.update((open) => !open);
  }

  /**
   * Flips the project switcher dropdown between open and closed.
   * @param anchorBottom - viewport y of the bottom edge of the element that opens it; the dropdown opens just below
   */
  toggleProjectSwitcher(anchorBottom?: number): void {
    if (anchorBottom !== undefined) {
      this.projectSwitcherTopSignal.set(anchorBottom + SWITCHER_GAP_PX);
    }
    this.projectSwitcherOpenSignal.update((open) => !open);
  }

  /** Forces the conversations sidebar drawer closed. */
  closeSidebar(): void {
    this.sidebarOpenSignal.set(false);
  }

  /** Forces the memory panel drawer closed. */
  closeMemory(): void {
    this.memoryOpenSignal.set(false);
  }

  /** Forces the command palette modal closed (⎋ binds here for any open overlay). */
  closePalette(): void {
    this.paletteOpenSignal.set(false);
  }

  /** Forces the project switcher dropdown closed. */
  closeProjectSwitcher(): void {
    this.projectSwitcherOpenSignal.set(false);
  }

  /** Bumps {@link restartRequested}, asking the chat view to restart its current conversation. */
  requestRestart(): void {
    this.restartRequestedSignal.update((n) => n + 1);
  }

  /** Bumps {@link findRequested}, asking the chat view to open the find bar of its active tab. */
  requestFind(): void {
    this.findRequestedSignal.update((n) => n + 1);
  }

  /** Bumps {@link newTabMenuRequested}, asking the tab strip to open its list of projects. */
  requestNewTabMenu(): void {
    this.newTabMenuRequestedSignal.update((n) => n + 1);
  }
}
