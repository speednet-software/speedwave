import {
  Injectable,
  computed,
  effect,
  inject,
  signal,
  untracked,
  type Signal,
} from '@angular/core';
import { Clipboard } from '@angular/cdk/clipboard';
import { TauriService } from './tauri.service';
import {
  closeChatTab,
  loadOpenCards,
  resetChatTabs,
  saveOpenCards,
  tabOwningTranscript,
} from './tauri-commands.generated';
import { ProjectStateService } from './project-state.service';
import { AnthropicModelsService } from './anthropic-models.service';
import { ClaudeControlService } from './claude-control.service';
import { PlanUsageService } from './plan-usage.service';
import { LoggerService } from './logger.service';
import { SlashService } from '../chat/slash/slash.service';
import { WindowFocusService } from './window-focus.service';
import {
  ChatSessionStore,
  MAX_CHAT_TABS,
  projectBlockedReason,
  type ChatStoreDeps,
  type ModelSelectionInput,
} from './chat-session-store';
import {
  CHAT_TITLE_CHANGED_EVENT,
  type ChatTitleChangedEvent,
  type TabStreamChunk,
} from '../models/chat';
import {
  CLAUDE_MODEL_SWITCH_FAILED_EVENT,
  type ClaudeModelSwitchFailedEvent,
} from '../models/claude-control';
import { CHAT_SESSION_EVENT, type ChatSessionEvent } from '../models/notifications';
import type { ConversationStateTree } from '../models/state-tree';
import type { OpenCard, OpenCards } from '../models/chat-cards';
import {
  type ChatInput,
  type ChatMessage,
  type MessageBlock,
  type SessionStats,
  type StreamChunk,
  type ProjectList,
  type AskUserQuestionBlock,
  type RateLimitInfo,
  type EntryMeta,
  type TurnUsage,
  type QueuedMessage,
} from '../models/chat';

export type {
  ChatInput,
  ChatMessage,
  MessageBlock,
  StreamChunk,
  ProjectList,
  SessionStats,
  AskUserQuestionBlock,
  RateLimitInfo,
  EntryMeta,
  TurnUsage,
  QueuedMessage,
  ModelSelectionInput,
};

export {
  MAX_CHAT_TABS,
  MODEL_SWITCH_NOT_APPLIED,
  MODEL_SWITCH_UNCONFIRMED,
  NEW_CONVERSATION_BUSY,
  NEW_CONVERSATION_STREAMING,
  SESSION_KEPT_MARKER,
  buildStateTreeFromLegacy,
  historyFitsTarget,
  isNotAuthenticatedError,
  mapContextOverflowError,
  mapNotLoggedInError,
  messageBlocksToState,
  modelSwitchRefused,
  stateBlocksToMessageBlocks,
  stateEntriesToChatMessages,
  toChatMessages,
  type LegacyStateSnapshot,
} from './chat-session-store';

export const NEW_CHAT_TAB_LIMIT = 'Close a chat tab to open a new one.';

export const CHAT_TAB_CLOSED = 'That chat tab was closed. Try again.';

const UNSEEN_MARK_DWELL_MS = 500;

/** Singleton service that holds chat session state across navigation. */
@Injectable({ providedIn: 'root' })
export class ChatStateService {
  private tauri = inject(TauriService);
  private projectState = inject(ProjectStateService);
  private anthropicModels = inject(AnthropicModelsService);
  private control = inject(ClaudeControlService);
  private planUsage = inject(PlanUsageService);
  private clipboard = inject(Clipboard);
  private log = inject(LoggerService);
  private windowFocus = inject(WindowFocusService);
  private slash = inject(SlashService);

  private readonly deps: ChatStoreDeps;

  private listenerSetup: Promise<void> | null = null;
  private _sawSwitching = false;
  private _resumeDecider: (() => Promise<'resume' | 'fresh'>) | null = null;
  private _boot: Promise<OpenCards | null> | null = null;
  private _restoreStarted = false;
  private _recentTabIds: readonly string[] = [];
  private _cardsSaved: Promise<void> = Promise.resolve();
  private _lastSavedCards = '';
  private _restorePending = false;

  private readonly _tabs = signal<ReadonlyMap<string, ChatSessionStore>>(new Map());
  private readonly _activeTabId = signal<string>('');
  private readonly _closingTabs = new Set<Promise<void>>();
  private readonly _closeRequest = signal<string | null>(null);
  private readonly _chatViewOpen = signal(false);
  private readonly _savingCards = signal(false);
  private readonly activeTabSeen = computed(
    () => this._chatViewOpen() && this.windowFocus.focused()
  );

  /** Every open chat tab keyed by its tab id. */
  readonly tabs: Signal<ReadonlyMap<string, ChatSessionStore>> = this._tabs.asReadonly();
  readonly closeRequest: Signal<string | null> = computed(() => {
    const id = this._closeRequest();
    return id !== null && this._tabs().has(id) ? id : null;
  });
  /** Tab id currently shown in the UI. */
  readonly activeTabId: Signal<string> = this._activeTabId.asReadonly();
  /** Store backing the active tab; every facade delegation flows through this. */
  readonly activeStore: Signal<ChatSessionStore> = computed(() => {
    const store = this._tabs().get(this._activeTabId());
    if (!store) throw new Error(`[chat-state] no store for active tab ${this._activeTabId()}`);
    return store;
  });
  readonly canOpenTab: Signal<boolean> = computed(() => this._tabs().size < MAX_CHAT_TABS);
  private readonly _lastTitleChange = signal<ChatTitleChangedEvent | null>(null);
  readonly lastTitleChange: Signal<ChatTitleChangedEvent | null> =
    this._lastTitleChange.asReadonly();

  readonly sessionAuthFailed: Signal<boolean> = computed(() =>
    Array.from(this._tabs().values()).some((store) => store.authFailed())
  );

  /** Reads Claude Code's control data as soon as a session answers `initialize`, and clears the mark of a tab the user keeps in view. */
  constructor() {
    this.deps = {
      tauri: this.tauri,
      projectState: this.projectState,
      anthropicModels: this.anthropicModels,
      control: this.control,
      planUsage: this.planUsage,
      clipboard: this.clipboard,
      log: this.log,
      slash: this.slash,
      ensureListeners: () => this.ensureListeners(),
    };
    const initial = this.makeStore();
    this._tabs.set(new Map([[initial.tabId, initial]]));
    this.setActiveTab(initial.tabId);

    effect(() => {
      const project = this.projectState.activeProject();
      if (!project || this.control.sessionInfoState(project).state !== 'ready') return;
      untracked(() => void this.activeStore().refreshControlData());
    });

    effect(() => {
      const open = this.openCardsSnapshot();
      if (open) untracked(() => this.saveCards(open));
    });

    effect((onCleanup) => {
      const store = this._tabs().get(this._activeTabId());
      if (!store?.unseenEvent() || !this.activeTabSeen()) return;
      const timer = setTimeout(() => store.markSeen(), UNSEEN_MARK_DWELL_MS);
      onCleanup(() => clearTimeout(timer));
    });
  }

  private openCardsSnapshot(): OpenCards | null {
    const project = this.projectState.activeProject();
    if (!this._savingCards() || !project || this.projectState.status() !== 'ready') return null;
    const cards: OpenCard[] = Array.from(this._tabs().values(), (store) => {
      const { sessionId, turnInProgress } = store.card();
      return {
        card_id: store.tabId,
        project,
        session_id: sessionId,
        turn_in_progress: turnInProgress,
      };
    });
    return { cards, active_card_id: this._activeTabId() };
  }

  private saveCards(open: OpenCards): void {
    const serialized = JSON.stringify(open);
    if (serialized === this._lastSavedCards) return;
    this._lastSavedCards = serialized;
    this._cardsSaved = this._cardsSaved
      .then(() => saveOpenCards<void>(this.tauri, { open }))
      .catch((err: unknown) => {
        this.log.warn(`[chat-state] save_open_cards invoke failed: ${String(err)}`);
      });
  }

  private makeStore(): ChatSessionStore {
    return new ChatSessionStore(crypto.randomUUID(), this.deps);
  }

  private addStore(store: ChatSessionStore): void {
    const map = new Map(this._tabs());
    map.set(store.tabId, store);
    this._tabs.set(map);
  }

  private setActiveTab(tabId: string): void {
    this._activeTabId.set(tabId);
    this.slash.setActiveSession(tabId);
    const open = this._tabs();
    this._recentTabIds = [
      tabId,
      ...this._recentTabIds.filter((id) => id !== tabId && open.has(id)),
    ];
  }

  private findTabOwning(sessionId: string): ChatSessionStore | undefined {
    for (const store of this._tabs().values()) {
      if (store.lastKnownSessionId === sessionId || store.optimisticSessionId === sessionId) {
        return store;
      }
    }
    return undefined;
  }

  private async backendOwnerOf(sessionId: string): Promise<ChatSessionStore | undefined> {
    if (this._tabs().size < 2) return undefined;
    try {
      const tabId = await tabOwningTranscript<string | null>(this.tauri, { sessionId });
      return tabId ? this._tabs().get(tabId) : undefined;
    } catch (err) {
      this.log.debug(`[chat-state] tab_owning_transcript failed: ${String(err)}`);
      return undefined;
    }
  }

  /**
   * Creates a new tab, eagerly starts its backend session, and activates it.
   * @returns The new tab's id.
   */
  async openTab(): Promise<string> {
    if (this._closingTabs.size > 0) await this.closingTabsSettled();
    if (!this.canOpenTab()) {
      throw new Error(`Cannot open more than ${MAX_CHAT_TABS} chat tabs`);
    }
    const store = this.makeStore();
    store.setResumeDecider(this._resumeDecider);
    this.addStore(store);
    await store.init();
    this.setActiveTab(store.tabId);
    return store.tabId;
  }

  private async openTabResuming(sessionId: string): Promise<void> {
    const store = this.makeStore();
    store.setResumeDecider(this._resumeDecider);
    this.addStore(store);
    await this.ensureListeners();
    await store.resumeConversation(sessionId);
    this.setActiveTab(store.tabId);
  }

  /**
   * Closes an idle tab, or asks to confirm for a working one.
   * @param tabId - Id of the tab to close.
   */
  async requestCloseTab(tabId: string): Promise<void> {
    if (this._tabs().get(tabId)?.isWorking()) this._closeRequest.set(tabId);
    else await this.closeTab(tabId);
  }

  /** Closes the tab awaiting confirmation. */
  async confirmCloseTab(): Promise<void> {
    const tabId = this.closeRequest();
    this._closeRequest.set(null);
    if (tabId !== null) await this.closeTab(tabId);
  }

  /** Keeps the tab awaiting confirmation open. */
  cancelCloseTab(): void {
    this._closeRequest.set(null);
  }

  private async closeTab(tabId: string): Promise<void> {
    const store = this._tabs().get(tabId);
    if (!store) return;
    const ids = Array.from(this._tabs().keys());
    const remaining = new Map(this._tabs());
    remaining.delete(tabId);
    store.dispose();
    const teardown = this.trackClosing(this.teardownTab(store));

    if (remaining.size === 0) {
      const fresh = this.makeStore();
      fresh.setResumeDecider(this._resumeDecider);
      const transitional = new Map(this._tabs());
      transitional.set(fresh.tabId, fresh);
      this._tabs.set(transitional);
      this.setActiveTab(fresh.tabId);
      remaining.set(fresh.tabId, fresh);
      this._tabs.set(remaining);
      await teardown;
      await fresh.init();
      return;
    }

    if (this._activeTabId() === tabId) {
      const index = ids.indexOf(tabId);
      this.setActiveTab(ids[index + 1] ?? ids[index - 1]);
    }
    this._tabs.set(remaining);
    await teardown;
  }

  private async teardownTab(store: ChatSessionStore): Promise<void> {
    if (store.isStreaming) {
      await store.stopConversation();
    }
    try {
      await closeChatTab(this.tauri, { tabId: store.tabId });
    } catch (err) {
      this.log.warn(`[chat-state] closeTab: close_chat_tab invoke failed: ${String(err)}`);
    }
  }

  private trackClosing(teardown: Promise<void>): Promise<void> {
    const settle = (): void => void this._closingTabs.delete(teardown);
    this._closingTabs.add(teardown);
    teardown.then(settle, settle);
    return teardown;
  }

  private async closingTabsSettled(): Promise<void> {
    while (this._closingTabs.size > 0) {
      await Promise.allSettled(this._closingTabs);
    }
  }

  /**
   * Moves a tab to another position in the strip; a no-op for an unknown tab id or an
   * unchanged position. The index is clamped to the strip.
   * @param tabId - Id of the tab to move.
   * @param toIndex - Position the tab takes after the move.
   */
  moveTab(tabId: string, toIndex: number): void {
    const ids = Array.from(this._tabs().keys());
    const from = ids.indexOf(tabId);
    if (from === -1) return;
    const to = Math.min(Math.max(toIndex, 0), ids.length - 1);
    if (to === from) return;
    ids.splice(from, 1);
    ids.splice(to, 0, tabId);
    const tabs = this._tabs();
    this._tabs.set(new Map(ids.map((id) => [id, tabs.get(id) as ChatSessionStore])));
  }

  /**
   * Activates a tab and returns its store; throws {@link CHAT_TAB_CLOSED} once it closed.
   * @param tabId - Id of the tab.
   * @returns The tab's store.
   */
  claimTab(tabId: string): ChatSessionStore {
    const store = this._tabs().get(tabId);
    if (!store) throw new Error(CHAT_TAB_CLOSED);
    this.activateTab(tabId);
    return store;
  }

  /**
   * Switches the active tab; a no-op for an unknown tab id.
   * @param tabId - Id of the tab to activate.
   */
  activateTab(tabId: string): void {
    if (!this._tabs().has(tabId)) return;
    this.setActiveTab(tabId);
  }

  /**
   * Lists the open tabs for the tab switcher.
   * @returns Tab ids, the most recently active first; a tab never active comes last, in strip order.
   */
  tabsByRecentUse(): string[] {
    const open = this._tabs();
    const recent = this._recentTabIds.filter((id) => open.has(id));
    return [...recent, ...Array.from(open.keys()).filter((id) => !recent.includes(id))];
  }

  /**
   * Records whether the chat view is on screen; `ChatComponent` sets it for its lifetime.
   * @param open - Whether the chat view is shown.
   */
  setChatViewOpen(open: boolean): void {
    this._chatViewOpen.set(open);
  }

  /**
   * Resumes a conversation: the tab owning it is activated (and reconnected if its session ended);
   * otherwise a new tab opens under the cap, and at the cap the active tab resumes in place.
   * @param sessionId - Session UUID to resume.
   */
  async openConversation(sessionId: string): Promise<void> {
    if (this._closingTabs.size > 0) await this.closingTabsSettled();
    const owner = this.findTabOwning(sessionId) ?? (await this.backendOwnerOf(sessionId));
    if (owner) {
      this.activateTab(owner.tabId);
      if (owner.sessionEnded()) {
        await owner.resumeConversation(sessionId);
      }
      return;
    }
    if (this.canOpenTab()) {
      await this.openTabResuming(sessionId);
      return;
    }
    await this.activeStore().resumeConversation(sessionId);
  }

  /** Stable per-tab id sent on every session-scoped Tauri command; the active tab's id. */
  get tabId(): string {
    return this.activeStore().tabId;
  }

  /** Completed messages (immutable — replaced on each change). */
  get messages(): readonly ChatMessage[] {
    return this.activeStore().messages;
  }

  /** Blocks accumulating during the current streaming assistant turn. */
  get currentBlocks(): readonly MessageBlock[] {
    return this.activeStore().currentBlocks;
  }

  /** Whether an assistant turn is currently streaming. */
  get isStreaming(): boolean {
    return this.activeStore().isStreaming;
  }
  /** Sets the streaming flag (tests and the stream listener gate). */
  set isStreaming(v: boolean) {
    this.activeStore().isStreaming = v;
  }

  /** Public read-only accessor for the queued slot. */
  get pendingQueue(): QueuedMessage | null {
    return this.activeStore().pendingQueue;
  }

  readonly pendingModelOverride: Signal<string | null> = computed(() =>
    this.activeStore().pendingModelOverride()
  );
  /** Effort level saved for new sessions that the active tab's live session did not confirm. */
  readonly deferredEffort: Signal<string | null> = computed(() =>
    this.activeStore().deferredEffort()
  );

  /**
   * Persists the effort pin, then applies it to the active tab: queued while the chat is busy,
   * sent to a live conversation as an `apply_flag_settings` control request, else respawned.
   * @param level - One of `defaults::EFFORT_LEVELS`.
   */
  applyEffortSelection(level: string): Promise<void> {
    return this.activeStore().applyEffortSelection(level);
  }

  /** Restarts the active tab's session so it launches with the deferred effort. */
  restartForDeferredEffort(): Promise<void> {
    return this.activeStore().restartForDeferredEffort();
  }

  readonly modelSelectionError: Signal<string> = computed(() =>
    this.activeStore().modelSelectionError()
  );

  /** Catalog id of the active tab's last composer pick (optimistic badge source). */
  readonly pickedModel: Signal<string> = computed(() => this.activeStore().pickedModel());

  /** Model the active tab's process launched with (override or project pin); null for neither. */
  readonly launchModel: Signal<string | null> = computed(() => this.activeStore().launchModel());

  /**
   * Takes a composer model pick for the active tab only (ADR-092).
   * @param sel - Selected model triad emitted by the model selector.
   */
  applyModelSelection(sel: ModelSelectionInput): Promise<void> {
    return this.activeStore().applyModelSelection(sel);
  }

  /** Session cost/usage stats from the most recent result. */
  get sessionStats(): SessionStats | null {
    return this.activeStore().sessionStats;
  }
  readonly sessionStatsFromState: Signal<SessionStats | null> = computed(() =>
    this.activeStore().sessionStatsFromState()
  );

  /** Context tokens of the last main-chain API call; survives stream reset. */
  get lastContextTokens(): number | null {
    return this.activeStore().lastContextTokens;
  }

  /** Test-only read access. */
  get turnId(): number {
    return this.activeStore().turnId;
  }

  /** Durable session id (test/Component read). */
  get lastKnownSessionId(): string | null {
    return this.activeStore().lastKnownSessionId;
  }
  /** Optimistic resume stamp (read by the view-session-id getter). */
  get optimisticSessionId(): string | null {
    return this.activeStore().optimisticSessionId;
  }

  /**
   * Registers the overflow decider (null restores auto-resume); kept at the facade so a project
   * switch carries it over to the fresh store.
   * @param cb - Decider callback, or null to unregister.
   */
  setResumeDecider(cb: (() => Promise<'resume' | 'fresh'>) | null): void {
    this._resumeDecider = cb;
    this.activeStore().setResumeDecider(cb);
  }

  /** Clears durable + optimistic session tracking (new conversation / delete). */
  clearSessionTracking(): void {
    this.activeStore().clearSessionTracking();
  }

  readonly state: Signal<ConversationStateTree> = computed(() => this.activeStore().state());

  /** Re-reads the plan limits and the context usage on demand (the usage popover opened). */
  refreshUsage(): Promise<void> {
    return this.activeStore().refreshUsage();
  }

  readonly messagesFromState: Signal<readonly ChatMessage[]> = computed(() =>
    this.activeStore().messagesFromState()
  );

  readonly isStreamingFromState: Signal<boolean> = computed(() =>
    this.activeStore().isStreamingFromState()
  );

  readonly hasConversation: Signal<boolean> = computed(() => this.activeStore().hasConversation());

  readonly newConversationBlockedReason: Signal<string> = computed(() =>
    this.activeStore().newConversationBlockedReason()
  );

  readonly newChatBlockedReason: Signal<string> = computed(() => {
    if (!this.canOpenTab()) return NEW_CHAT_TAB_LIMIT;
    return projectBlockedReason(this.projectState);
  });

  readonly sessionStartInFlightFromState: Signal<boolean> = computed(() =>
    this.activeStore().sessionStartInFlightFromState()
  );

  /** Whether a chat session for the active tab is on its way: a start, a resume or a restart. */
  readonly sessionAwaitedFromState: Signal<boolean> = computed(() =>
    this.activeStore().sessionAwaitedFromState()
  );

  readonly loadingTranscriptFromState: Signal<boolean> = computed(() =>
    this.activeStore().loadingTranscriptFromState()
  );

  /** Mark the start of a transcript fetch (shows the loader). */
  beginTranscriptLoad(): void {
    this.activeStore().beginTranscriptLoad();
  }

  /** Mark the end of a transcript fetch (hides the loader). */
  endTranscriptLoad(): void {
    this.activeStore().endTranscriptLoad();
  }

  /** Mark a resume's session start in flight until the returned function runs. */
  beginStartingSession(): () => void {
    return this.activeStore().beginStartingSession();
  }

  readonly retryEnabled: Signal<boolean> = computed(() => this.activeStore().retryEnabled());

  readonly currentBlocksFromState: Signal<readonly MessageBlock[]> = computed(() =>
    this.activeStore().currentBlocksFromState()
  );

  readonly pendingQueueFromState: Signal<QueuedMessage | null> = computed(() =>
    this.activeStore().pendingQueueFromState()
  );

  /**
   * Test-only setter for private backing fields.
   * @param state - Partial state to merge into the service.
   * @internal
   */
  _setState(
    state: Partial<{
      messages: ChatMessage[];
      currentBlocks: MessageBlock[];
      sessionStats: SessionStats | null;
      pendingQueue: QueuedMessage | null;
    }>
  ): void {
    this.activeStore()._setState(state);
  }

  private ensureListeners(): Promise<void> {
    this.listenerSetup ??= (async () => {
      await this.setupStreamListener();
      await this.setupModelSwitchListener();
      await this.setupSessionEventListener();
      await this.setupTitleChangedListener();
      this.setupProjectStateListeners();
      this.setupRestartResumeListeners();
      void this.activeStore().refreshLlmConfigCache();
    })().catch((err: unknown) => {
      this.listenerSetup = null;
      throw err;
    });
    return this.listenerSetup;
  }

  /** Ensures the stream listener runs exactly once. Waits for project ready before starting chat. */
  async init(): Promise<void> {
    this._boot ??= this.bootTabs();
    const saved = await this._boot;
    if (saved !== null && !this._restoreStarted) {
      this._restoreStarted = true;
      this._restorePending = true;
      this.restoreWhenReady(saved);
    }
    let started: Promise<void>;
    if (this._restorePending) {
      started = this.ensureListeners();
    } else {
      this._savingCards.set(true);
      started = this.activeStore().init();
    }
    return started;
  }

  private async bootTabs(): Promise<OpenCards | null> {
    try {
      await resetChatTabs(this.tauri);
    } catch (err) {
      this.log.warn(`[chat-state] init: reset_chat_tabs invoke failed: ${String(err)}`);
    }
    return this.loadSavedCards();
  }

  private async loadSavedCards(): Promise<OpenCards | null> {
    let loaded: OpenCards | null = null;
    try {
      const saved = await loadOpenCards<OpenCards | undefined>(this.tauri);
      if (saved && saved.cards.length > 0) loaded = saved;
    } catch (err) {
      this.log.warn(`[chat-state] init: load_open_cards invoke failed: ${String(err)}`);
    }
    return loaded;
  }

  private restoreWhenReady(saved: OpenCards): void {
    if (this.projectState.status() === 'ready') {
      void this.restoreCards(saved);
    } else {
      const unsubscribe = this.projectState.onProjectReady(() => {
        unsubscribe();
        void this.restoreCards(saved);
      });
    }
  }

  private async restoreCards(saved: OpenCards): Promise<void> {
    try {
      await this.restoreSavedCards(saved);
    } finally {
      this._restorePending = false;
      this._savingCards.set(true);
    }
  }

  private async restoreSavedCards(saved: OpenCards): Promise<void> {
    await this.ensureListeners();
    const project = this.projectState.activeProject();
    const cards = saved.cards.filter((card) => card.project === project);
    if (cards.length < saved.cards.length) {
      this.log.warn(
        `[chat-state] restore: skipped ${saved.cards.length - cards.length} of ${saved.cards.length} saved cards of another project`
      );
    }
    const stores = cards.map((card) => {
      const store = new ChatSessionStore(card.card_id, this.deps);
      store.setResumeDecider(this._resumeDecider);
      return store;
    });
    if (stores.length === 0) {
      await this.activeStore().init();
    } else {
      await this.restoreStores(stores, cards, saved.active_card_id);
    }
  }

  private async restoreStores(
    stores: readonly ChatSessionStore[],
    cards: readonly OpenCard[],
    activeCardId: string | null
  ): Promise<void> {
    for (const store of this._tabs().values()) store.dispose();
    this._tabs.set(new Map(stores.map((store) => [store.tabId, store])));
    const active = stores.find((store) => store.tabId === activeCardId) ?? stores[0];
    this.setActiveTab(active.tabId);

    const resumeOrder = [active, ...stores.filter((store) => store !== active)];
    for (const store of resumeOrder) {
      const card = cards[stores.indexOf(store)];
      await this.restoreCard(store, card);
    }
  }

  private async restoreCard(store: ChatSessionStore, card: OpenCard): Promise<void> {
    if (card.session_id === null) {
      await store.init();
    } else {
      const resumed = await store.resumeConversation(card.session_id);
      if (resumed && card.turn_in_progress) store.markTurnCutOff();
      if (!resumed && this._tabs().has(store.tabId)) {
        this.log.warn('[chat-state] restore: skipped a card whose session could not be resumed');
        await this.closeTab(store.tabId);
      }
    }
  }

  /**
   * Opens a new tab for a new chat.
   * @returns Id of the tab that holds the new chat.
   */
  async openNewChat(): Promise<string> {
    const blocked = this.newChatBlockedReason();
    if (blocked) throw new Error(blocked);
    return this.openTab();
  }

  /**
   * Accepts a plain string (text-only) or `ChatInput` with attachments.
   * @param input - Raw text or composer bundle.
   * @param displayText - Overrides the bubble's surface text (plan-mode prefix flow).
   */
  sendMessage(input: string | ChatInput, displayText?: string): Promise<void> {
    return this.activeStore().sendMessage(input, displayText);
  }

  /**
   * Records one slot's answer for a multi-question AskUserQuestion block.
   * @param toolUseId - Tool_use_id of the AskUserQuestion control_request.
   * @param questionIdx - Slot index being answered (0-based).
   * @param value - Chosen value (multi-select labels pre-joined with `", "`).
   */
  submitAnswer(toolUseId: string, questionIdx: number, value: string): Promise<void> {
    return this.activeStore().submitAnswer(toolUseId, questionIdx, value);
  }

  /**
   * Stops the current Claude turn (no-op when not streaming). Resets UI state
   * synchronously to re-enable input, then fires the backend stop in background.
   */
  stopConversation(): Promise<void> {
    return this.activeStore().stopConversation();
  }

  /**
   * Processes a streaming chunk from the Claude subprocess, into the active tab's store.
   * Uses immutable updates: currentBlocks is replaced on every mutation.
   * @param chunk - The stream chunk to handle.
   */
  handleStreamChunk(chunk: StreamChunk): void {
    this.activeStore().handleStreamChunk(chunk);
  }

  /** Clears all chat state to start a fresh conversation. */
  resetForNewConversation(): void {
    this.activeStore().resetForNewConversation();
  }

  /**
   * Replaces the current messages with a pre-loaded set (e.g. from a transcript).
   * @param msgs - The messages to load.
   */
  loadMessages(msgs: ChatMessage[]): void {
    this.activeStore().loadMessages(msgs);
  }

  /**
   * Seeds the session id (resume or stream-start SystemInit) so retry / queue
   * can run before the first `Result`.
   * @param sessionId - Session uuid from a resume or a SystemInit chunk.
   */
  seedSessionId(sessionId: string): void {
    this.activeStore().seedSessionId(sessionId);
  }

  /**
   * Queue a message as the next turn (ADR-045); replace semantics.
   * @param text - The message to queue.
   */
  queueMessage(text: string): Promise<string | null> {
    return this.activeStore().queueMessage(text);
  }

  /** Cancel the queued message for the active session; no-op when empty. */
  cancelQueuedMessage(): Promise<void> {
    return this.activeStore().cancelQueuedMessage();
  }

  /**
   * Copies the message at `index` to the clipboard; elides tool/thinking/ask_user blocks.
   * @param index - Index into `messages` of the entry to copy.
   * @returns `true` on success, `false` on out-of-range / empty / write failure.
   */
  copyMessage(index: number): boolean {
    return this.activeStore().copyMessage(index);
  }

  /** Returns whether the last assistant turn can be retried (ADR-046). */
  canRetryLastAssistant(): boolean {
    return this.activeStore().canRetryLastAssistant();
  }

  /** Retries the last assistant turn via the backend `retry_last_turn` command (ADR-046). */
  retryLastAssistant(): Promise<void> {
    return this.activeStore().retryLastAssistant();
  }

  /**
   * Service-level (not component-level) so it works whether or not a ChatComponent is mounted.
   * Alias for {@link openConversation}.
   * @param sessionId - session UUID to resume.
   */
  resumeConversation(sessionId: string): Promise<void> {
    return this.openConversation(sessionId);
  }

  /** Re-reads `get_llm_config()` and updates the chat fallback-chain cache. */
  refreshLlmConfigCache(): Promise<void> {
    return this.activeStore().refreshLlmConfigCache();
  }

  /**
   * Re-reads `get_llm_config()` into every open tab's fallback-chain cache, since a provider
   * config save is project-level.
   */
  async refreshLlmConfigCacheAll(): Promise<void> {
    await Promise.all(Array.from(this._tabs().values(), (store) => store.refreshLlmConfigCache()));
  }

  private setupProjectStateListeners(): void {
    this.projectState.onChange(() => {
      const status = this.projectState.status();
      const project = this.projectState.activeProject();
      if (
        project &&
        (status === 'no_provider' || status === 'auth_required' || status === 'apply_required')
      ) {
        this.planUsage.drop(project);
      }
      if (status === 'switching') {
        this._sawSwitching = true;
        this.resetTabsForProjectSwitch();
      } else if (status === 'ready') {
        for (const store of this._tabs().values()) store.releaseAuthFailure();
        void this.refreshLlmConfigCache();
        if (this._sawSwitching) {
          this._sawSwitching = false;
          void this.activeStore().startChatSession();
        }
      }
    });
  }

  private resetTabsForProjectSwitch(): void {
    for (const store of this._tabs().values()) {
      store.dispose();
    }
    const fresh = this.makeStore();
    fresh.setResumeDecider(this._resumeDecider);
    this._tabs.set(new Map([[fresh.tabId, fresh]]));
    this.setActiveTab(fresh.tabId);
  }

  private setupRestartResumeListeners(): void {
    this.projectState.onRestartBegin(async () => {
      await this.activeStore().interruptForRestart();
    });
    this.projectState.onRestartFailed(() => {
      for (const store of this._tabs().values()) store.releasePicksAfterFailedRestart();
    });
    this.projectState.onRestartAbandoned(() => {
      void this.activeStore().resumeAfterAbandonedRestart();
    });
    this.projectState.onRestartComplete(() => {
      const activeTabId = this._activeTabId();
      const others = Array.from(this._tabs().values()).filter(
        (store) =>
          store.tabId !== activeTabId &&
          (store.lastKnownSessionId !== null || store.optimisticSessionId !== null)
      );
      void this.activeStore().decideResumeAfterRestart();
      void this.resumeTabsAfterRestart(others);
    });
  }

  private async resumeTabsAfterRestart(stores: readonly ChatSessionStore[]): Promise<void> {
    for (const store of stores) {
      store.markSessionEnded();
      const id = store.lastKnownSessionId;
      if (id !== null) await store.resumeConversation(id);
    }
  }

  private async setupModelSwitchListener(): Promise<void> {
    try {
      await this.tauri.listen<ClaudeModelSwitchFailedEvent>(
        CLAUDE_MODEL_SWITCH_FAILED_EVENT,
        (event) => {
          const { project, tab_id, model, reason } = event.payload;
          if (project !== this.projectState.activeProject()) return;
          this._tabs().get(tab_id)?.reportModelSwitchFailed(model, reason);
        }
      );
    } catch (err) {
      this.log.warn(`[chat-state] Failed to listen for model switch failures: ${String(err)}`);
    }
  }

  private async setupSessionEventListener(): Promise<void> {
    try {
      await this.tauri.listen<ChatSessionEvent>(CHAT_SESSION_EVENT, (event) => {
        const { project, tab_id, kind } = event.payload;
        if (project !== this.projectState.activeProject()) return;
        if (tab_id === this._activeTabId() && this.activeTabSeen()) return;
        this._tabs().get(tab_id)?.markUnseen(kind);
      });
    } catch (err) {
      this.log.warn(`[chat-state] Failed to listen for chat session events: ${String(err)}`);
    }
  }

  private async setupTitleChangedListener(): Promise<void> {
    try {
      await this.tauri.listen<ChatTitleChangedEvent>(CHAT_TITLE_CHANGED_EVENT, (event) => {
        const change = event.payload;
        if (change.project !== this.projectState.activeProject()) return;
        this._tabs().get(change.tab_id)?.applyTitle(change.session_id, change.title);
        this._lastTitleChange.set(change);
      });
    } catch (err) {
      this.log.warn(`[chat-state] Failed to listen for session title changes: ${String(err)}`);
    }
  }

  private async setupStreamListener(): Promise<void> {
    try {
      await this.tauri.listen<TabStreamChunk>('chat_stream', (event) => {
        const chunk = event.payload;
        this._tabs().get(chunk.tab_id)?.receiveChunk(chunk);
      });
    } catch (err) {
      if (this.tauri.isRunningInTauri()) {
        this.log.error(`[chat-state] Failed to set up stream listener: ${String(err)}`);
        this.projectState.status.set('error');
        this.projectState.error = `Failed to set up stream listener: ${err}`;
      }
    }
  }
}
