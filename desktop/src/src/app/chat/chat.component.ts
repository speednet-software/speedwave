import {
  ChangeDetectionStrategy,
  ChangeDetectorRef,
  Component,
  Injector,
  OnDestroy,
  OnInit,
  ViewChild,
  afterNextRender,
  computed,
  effect,
  inject,
  signal,
  untracked,
} from '@angular/core';
import { CommonModule } from '@angular/common';
import { Router, RouterLink } from '@angular/router';
import { TauriService } from '../services/tauri.service';
import {
  deleteConversation,
  getGitBranch,
  getProjectMemory,
  listConversations,
  openUrl,
  setDefaultLlmPair,
} from '../services/tauri-commands.generated';
import { ChatStateService } from '../services/chat-state.service';
import { PlanUsageService } from '../services/plan-usage.service';
import { SpinIconComponent } from '../shared/spin-icon.component';
import {
  ProjectStateService,
  START_PROGRESS_LABEL,
  type ProjectStatus,
} from '../services/project-state.service';
import { UiStateService } from '../services/ui-state.service';
import { FeatureFlagsService } from '../services/feature-flags.service';
import { LlmPairsService } from '../services/llm-pairs.service';
import type { ChatSelection, ModelChoice } from '../models/llm-configuration';
import { WindowFocusService } from '../services/window-focus.service';
import { LoggerService } from '../services/logger.service';
import type { ConversationSummary, ChatAttachment, StagedTranscript } from '../models/chat';
import { formatContextLabel } from '../models/llm';
import { ChatHeaderComponent } from './header/chat-header.component';
import { ChatTabSwitcherComponent } from './chat-tabs/chat-tab-switcher.component';
import { ChatMessageListComponent } from './message-list/chat-message-list.component';
import { ComposerComponent } from './composer/composer.component';
import { SessionStatsComponent } from './session-stats/session-stats.component';
import { MemoryPanelComponent } from './memory-panel/memory-panel.component';
import { TaskPlanPanelComponent } from './task-plan/task-plan-panel.component';
import { WorkStepsDrawerComponent } from './work-steps-drawer/work-steps-drawer.component';
import { findGroup, syncTarget, type GroupTarget, type WorkStepsGroup } from './blocks/work-steps';
import { AgentPanelComponent } from './agents/agent-panel.component';
import { ConversationsSidebarComponent } from './conversations-sidebar/conversations-sidebar.component';
import { ModalOverlayComponent } from '../shell/modal-overlay/modal-overlay.component';
import { capitalizeLevel } from './composer/model-selector/effort-slider.component';
import { onRequestCounter } from '../shared/request-counter';
import { projectSectionPath } from '../projects/project-sections';

const START_FAILED_LABEL: Partial<Record<ProjectStatus, string>> = {
  checking: 'checking containers failed',
  starting: 'starting containers failed',
  rebuilding: 'rebuilding images failed',
};

/** Chat component that handles message rendering, user input, and streaming responses from Claude. */
@Component({
  selector: 'app-chat',
  imports: [
    CommonModule,
    RouterLink,
    ChatHeaderComponent,
    ChatTabSwitcherComponent,
    ChatMessageListComponent,
    ComposerComponent,
    SessionStatsComponent,
    MemoryPanelComponent,
    WorkStepsDrawerComponent,
    TaskPlanPanelComponent,
    AgentPanelComponent,
    ConversationsSidebarComponent,
    ModalOverlayComponent,
    SpinIconComponent,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './chat.component.html',
  host: {
    class: 'flex min-h-0 flex-1 flex-col overflow-hidden',
    '(click)': 'onLinkClick($event)',
    '(document:keydown.escape)': 'onEscape($event)',
  },
})
export class ChatComponent implements OnInit, OnDestroy {
  conversations: readonly ConversationSummary[] = [];
  conversationsProject: string | null = null;
  historyLoading = false;
  historyError = '';
  projectMemory = '';
  memoryError = '';
  readonly gitBranch = signal<string | null>(null);
  private readonly workStepsTarget = signal<GroupTarget | null>(null);
  protected readonly workStepsFocusError = signal(false);
  protected readonly workStepsGroup = computed(() => {
    const target = this.workStepsTarget();
    if (target === null) return null;
    const entries = this.chat.messagesFromState();
    const live = this.chat.currentBlocksFromState();
    const streaming = this.chat.isStreamingFromState();
    const followed = syncTarget(target, entries, live, streaming);
    return followed && findGroup(followed, entries, live, streaming);
  });
  readonly lastAssistantIndex = computed(() => {
    const msgs = this.chat.messagesFromState();
    for (let i = msgs.length - 1; i >= 0; i -= 1) {
      if (msgs[i].role === 'assistant') return i;
    }
    return -1;
  });

  readonly deferredEffortLabel = computed(() => {
    const level = this.chat.deferredEffort();
    return level ? capitalizeLevel(level) : '';
  });

  readonly composerContextLabel = computed(() => {
    const windowSize = this.chat.sessionStatsFromState()?.context_window_size;
    return windowSize ? formatContextLabel(windowSize) : '';
  });

  readonly usageClock = signal(Date.now());
  readonly planLimits = computed(() =>
    this.planUsage.limits(this.chat.activeTabProject(), this.usageClock())
  );
  readonly planLimitSignal = computed(() =>
    this.planUsage.lastSignal(this.chat.activeTabProject())
  );

  protected readonly llmPath = computed(() =>
    projectSectionPath(this.chat.activeTabProject(), 'llm')
  );
  protected readonly integrationsPath = computed(() =>
    projectSectionPath(this.chat.activeTabProject(), 'integrations')
  );
  protected readonly startProgress = computed(
    () => START_PROGRESS_LABEL[this.chat.activeTabStatus()] ?? 'Preparing the project...'
  );

  protected readonly startFailedStep = computed(() => {
    const step = this.chat.activeStore().projectStart().failedStep;
    return (step && START_FAILED_LABEL[step]) || 'project start failed';
  });

  readonly contextOverflowOpen = signal(false);
  private contextOverflowResolve: ((choice: 'resume' | 'fresh') => void) | null = null;

  readonly restartConfirmOpen = signal(false);
  readonly restartConfirmBody = signal('');

  readonly pairChangeOpen = signal(false);
  readonly pairChangeTitle = signal('');
  readonly pairChangeBody = signal('');
  protected readonly pairChangeError = signal('');
  private pendingSelection: ChatSelection | null = null;

  protected readonly chatPair = computed(() => this.chat.chatPair());
  protected readonly configurationName = computed(() => this.chatPair()?.configuration?.name ?? '');
  protected readonly otherChoices = computed<ModelChoice[]>(() => {
    const pair = this.chatPair();
    const project = this.chat.activeTabProject();
    let others: ModelChoice[] = [];
    if (pair && project && this.flags.enabled('experimental_harnesses')) {
      others = (
        this.pairs.choices(project).find((h) => h.slug === pair.harness)?.models ?? []
      ).filter((m) => m.configuration_id !== pair.configuration_id);
    }
    return others;
  });

  private readonly signInDismissedFor = signal<string | null>(null);
  protected readonly signedOutName = computed(() => {
    const configuration = this.chatPair()?.configuration;
    const signedOut =
      configuration?.status === 'not_signed_in' && this.signInDismissedFor() !== configuration.id;
    return signedOut ? configuration.name : '';
  });

  @ViewChild('composer') private composer?: ComposerComponent;
  @ViewChild(ChatMessageListComponent) private messageList?: ChatMessageListComponent;

  readonly chat = inject(ChatStateService);

  readonly holdsDraftOnSend = (attachmentCount: number): boolean =>
    this.chat.activeStore().holdsDraftOnSend(attachmentCount);
  readonly projectState = inject(ProjectStateService);
  private readonly planUsage = inject(PlanUsageService);
  readonly ui = inject(UiStateService);
  private cdr = inject(ChangeDetectorRef);
  private tauri = inject(TauriService);
  private router = inject(Router);
  private log = inject(LoggerService);
  private readonly injector = inject(Injector);
  private readonly flags = inject(FeatureFlagsService);
  private readonly pairs = inject(LlmPairsService);
  private readonly windowFocus = inject(WindowFocusService);
  private unsubProjectReady: (() => void) | null = null;
  private unsubAuthWatch: (() => void) | null = null;

  /** Read-only aliases over the UI-state signals; the template binds these. */
  get showHistory(): boolean {
    return this.ui.sidebarOpen();
  }
  /** Read-only alias — see {@link showHistory}. */
  get showMemory(): boolean {
    return this.ui.memoryOpen();
  }

  /** Active live-chat session id; state owned by ChatStateService. */
  get currentViewSessionId(): string | null {
    return this.chat.sessionStats?.session_id ?? this.chat.optimisticSessionId;
  }

  /** Wires effects driven by the state-tree signal and the drawer toggles. */
  constructor() {
    this.chat.setChatViewOpen(true);
    let wasStreaming = false;
    effect(() => {
      const streaming = this.chat.isStreamingFromState();
      if (wasStreaming && !streaming) {
        void this.refreshGitBranch();
      }
      wasStreaming = streaming;
      this.cdr.markForCheck();
    });

    effect(() => {
      if (this.windowFocus.focused()) void this.chat.refreshChatPair();
    });

    effect(() => {
      if (this.ui.sidebarOpen()) void this.loadConversations();
    });
    effect(() => {
      const change = this.chat.lastTitleChange();
      if (!change) return;
      this.conversations = this.conversations.map((c) =>
        c.session_id === change.session_id ? { ...c, title: change.title } : c
      );
      this.cdr.markForCheck();
    });
    effect(() => {
      void this.chat.activeTabProject();
      if (this.ui.memoryOpen()) void this.loadProjectMemory();
    });

    effect(() => {
      void this.chat.activeTabId();
      void this.chat.activeTabProject();
      untracked(() => this.closeWorkSteps());
    });

    effect(() => {
      void this.chat.activeTabProject();
      untracked(() => {
        this.conversations = [];
        this.cdr.markForCheck();
        if (this.showHistory) void this.loadConversations();
      });
    });

    effect(() => {
      const target = this.workStepsTarget();
      if (target === null) return;
      const entries = this.chat.messagesFromState();
      const live = this.chat.currentBlocksFromState();
      const streaming = this.chat.isStreamingFromState();
      untracked(() => {
        const next = syncTarget(target, entries, live, streaming);
        if (next !== target) this.workStepsTarget.set(next);
      });
    });

    effect(() => {
      const activeId = this.chat.activeTabId();
      untracked(() => {
        const outgoingId = this.previousTabId;
        this.previousTabId = activeId;
        if (outgoingId === activeId) return;
        this.saveOutgoingTabState(outgoingId);
        this.restoreIncomingTabState(activeId);
      });
    });

    onRequestCounter(this.ui.restartRequested, () => void this.newConversation());
    onRequestCounter(this.ui.findRequested, () => this.openFind());

    this.restoreIncomingTabState(this.previousTabId);
  }

  private previousTabId: string = this.chat.activeTabId();
  /** Tab id whose composer restore is still queued; guards against saving its stale pre-restore content. */
  private pendingRestoreTabId: string | null = null;
  /** Bumped on every ⌘F so the message list puts the caret into the find bar. */
  readonly findFocusRequest = signal(0);

  /**
   * Opens the active tab's find bar with the chat's current selection as the query (a single line
   * inside the message list), else with the tab's last query, and focuses the field.
   */
  openFind(): void {
    this.chat.activeStore().openFind(this.messageList?.selectedText() ?? '');
    this.findFocusRequest.update((n) => n + 1);
    this.cdr.markForCheck();
  }

  /** Closes the active tab's find bar and hands the focus back to the composer. */
  onFindClosed(): void {
    this.chat.activeStore().closeFind();
    this.composer?.focusInput();
    this.cdr.markForCheck();
  }

  /**
   * Snapshots the outgoing tab's draft, plan mode and scroll offset before the view rebinds.
   * @param tabId - Id of the tab being switched or navigated away from.
   */
  private saveOutgoingTabState(tabId: string): void {
    if (tabId === this.pendingRestoreTabId) return;
    const store = this.chat.tabs().get(tabId);
    if (!store || !this.composer) return;
    store.composerDraft.set(this.composer.text.value);
    store.composerPlanMode.set(this.composer.planMode());
    const list = this.messageList;
    const el = list?.scrollContainer?.nativeElement;
    store.scrollPosition = el && !list?.followsNewOutput() ? el.scrollTop : null;
  }

  /**
   * Restores the incoming tab's draft, plan mode and scroll offset after the view has rebound.
   * @param tabId - Id of the tab being switched or navigated to.
   */
  private restoreIncomingTabState(tabId: string): void {
    const store = this.chat.tabs().get(tabId);
    if (!store) return;
    const transcriptPending = store.composerPromptDraft() !== '';
    const applyDraft = (): void => {
      if (this.pendingRestoreTabId === tabId) this.pendingRestoreTabId = null;
      if (!this.composer || this.chat.activeTabId() !== tabId) return;
      if (!transcriptPending) {
        this.composer.setText(store.composerDraft());
      }
      this.composer.setPlanMode(store.composerPlanMode());
    };
    if (this.composer) {
      applyDraft();
    } else {
      this.pendingRestoreTabId = tabId;
      afterNextRender(applyDraft, { injector: this.injector });
    }
    afterNextRender(
      () => {
        if (this.chat.activeTabId() !== tabId) return;
        const el = this.messageList?.scrollContainer?.nativeElement;
        if (!el) return;
        el.scrollTop = store.scrollPosition ?? el.scrollHeight;
      },
      { injector: this.injector }
    );
  }

  /** Boots the chat session and subscribes to project lifecycle events (auth + ready). */
  async ngOnInit(): Promise<void> {
    await Promise.all([this.chat.init(), this.refreshGitBranch()]);
    this.cdr.markForCheck();

    this.unsubAuthWatch = this.projectState.onChange(() => {
      if (this.chat.activeTabStatus() === 'auth_required' && !this.chat.sessionAuthFailed()) {
        void this.router.navigateByUrl(this.llmPath());
      }
    });

    this.chat.setResumeDecider(() => this.promptResumeOrFresh());

    this.unsubProjectReady = this.projectState.onProjectReady(async () => {
      const wasHistoryOpen = this.showHistory;
      const wasMemoryOpen = this.showMemory;
      this.conversations = [];
      this.projectMemory = '';
      this.memoryError = '';
      this.cdr.markForCheck();
      await this.refreshGitBranch(true);
      if (wasHistoryOpen) {
        await this.loadConversations();
      }
      if (wasMemoryOpen) {
        await this.loadProjectMemory();
      }
    });
  }

  private static readonly GIT_BRANCH_TTL_MS = 1500;
  private gitBranchLastReadAt = 0;

  private async refreshGitBranch(force = false): Promise<void> {
    const project = this.chat.activeTabProject();
    if (!project) {
      this.gitBranch.set(null);
      return;
    }
    const now = Date.now();
    if (!force && now - this.gitBranchLastReadAt < ChatComponent.GIT_BRANCH_TTL_MS) {
      return;
    }
    this.gitBranchLastReadAt = now;
    try {
      const branch = await getGitBranch<string | null>(this.tauri, { project });
      this.gitBranch.set(branch);
    } catch {
      this.gitBranch.set(null);
    }
  }

  private hasUnansweredQuestion(): boolean {
    return this.chat
      .currentBlocksFromState()
      .some((b) => b.type === 'ask_user' && b.question.answers.some((a) => a === null));
  }

  /**
   * ESC stops the turn unless an AskUserQuestion awaits an answer. Wired via the
   * `host` decorator metadata (project forbids `@HostListener`).
   * @param event - keyboard event; consumed (preventDefault) when we handle it.
   */
  onEscape(event: Event): void {
    if (this.workStepsTarget() !== null) {
      this.closeWorkSteps();
      event.preventDefault();
      return;
    }
    if (event.defaultPrevented) return;
    if (!this.chat.isStreaming) return;
    if (this.hasUnansweredQuestion()) return;
    event.preventDefault();
    this.chat.stopConversation();
  }

  /** Stops the current turn unconditionally (Stop button). */
  async onStopClicked(): Promise<void> {
    await this.chat.stopConversation();
  }

  /** The usage popover opened: re-evaluate reset times and re-read the limits and the context. */
  onUsageOpened(): void {
    this.usageClock.set(Date.now());
    void this.chat.refreshUsage();
  }

  /**
   * Composer submit handler.
   * @param event - Composer payload.
   * @param event.payload - Wire-side text (may carry plan-mode prefix).
   * @param event.displayText - Text shown in the local bubble.
   * @param event.attachments - Preprocessed paste attachments (or empty).
   */
  async sendMessage(event: {
    payload: string;
    displayText: string;
    attachments?: ChatAttachment[];
  }): Promise<void> {
    const attachments = event?.attachments ?? [];
    if (this.chat.isStreaming) return;
    if (!event?.payload && attachments.length === 0) return;
    this.cdr.markForCheck();
    const store = this.chat.activeStore();
    const staged = store.stagedTranscript();
    const draftHeld = store.holdsDraftOnSend(attachments.length);
    await this.chat.sendMessage(
      { text: withStagedTranscript(event.payload ?? '', staged), attachments },
      event.displayText
    );
    if (staged && !draftHeld) store.unstageTranscript(staged);
  }

  /**
   * ADR-045 — composer signalled a queue request (user sent while streaming).
   * @param text Trimmed payload to queue.
   */
  async onQueueRequested(text: string): Promise<void> {
    if (!text) return;
    const store = this.chat.activeStore();
    const staged = store.stagedTranscript();
    await this.chat.queueMessage(withStagedTranscript(text, staged));
    if (staged) store.unstageTranscript(staged);
    this.cdr.markForCheck();
  }

  /** ADR-045 — composer signalled queue cancellation (X button). */
  async onQueueCancelled(): Promise<void> {
    await this.chat.cancelQueuedMessage();
    this.cdr.markForCheck();
  }

  /**
   * Forwards an answered AskUserQuestion slot to the chat-state service.
   * @param event - tool id, slot index, and the chosen value (single string;
   *   multi-select labels are joined with `", "` upstream).
   * @param event.toolId Identifier of the AskUserQuestion tool call being answered.
   * @param event.questionIdx Zero-based index of the answered slot within the questions array.
   * @param event.value Final answer string forwarded to the agent SDK.
   */
  async onQuestionAnswered(event: {
    toolId: string;
    questionIdx: number;
    value: string;
  }): Promise<void> {
    try {
      await this.chat.submitAnswer(event.toolId, event.questionIdx, event.value);
    } catch (err) {
      this.log.error(`[chat] onQuestionAnswered: unexpected error: ${String(err)}`);
    }
  }

  /**
   * Returns true when the assistant entry is the most recent message; gates Retry.
   * @param index - Index into `messagesFromState()` of the entry under test.
   */
  isLastAssistant(index: number): boolean {
    return index === this.lastAssistantIndex();
  }

  /** Flips the sidebar signal; data load is driven by the constructor effect. */
  toggleHistory(): void {
    this.ui.toggleSidebar();
    this.cdr.markForCheck();
  }

  /** Fetches the past sessions of the active tab's project. */
  async loadConversations(): Promise<void> {
    this.historyLoading = true;
    this.historyError = '';
    this.cdr.markForCheck();
    try {
      const project = this.chat.activeTabProject();
      const listed = project
        ? await listConversations<ConversationSummary[]>(this.tauri, { project })
        : [];
      this.conversations = listed;
      this.conversationsProject = project;
    } catch (err) {
      this.log.error(`[chat] loadConversations failed: ${String(err)}`);
      this.historyError = `Failed to load conversations: ${err}`;
      this.conversations = [];
    } finally {
      this.historyLoading = false;
      this.cdr.markForCheck();
    }
  }

  /**
   * Delegates to the service, which owns resume so it keeps working even if this component unmounts mid-resume.
   * @param sessionId - session UUID to resume.
   * @param project - project whose conversation list the session was chosen from.
   */
  async resumeConversation(
    sessionId: string,
    project: string | null = this.chat.activeTabProject()
  ): Promise<void> {
    this.ui.closeSidebar();
    this.closeWorkSteps();
    await this.chat.resumeConversation(sessionId, project);
    this.cdr.markForCheck();
  }

  /**
   * Deletes a conversation's transcript file; resets live chat if currently active.
   * @param sessionId - session UUID to delete.
   */
  async deleteConversation(sessionId: string): Promise<void> {
    const project = this.chat.activeTabProject();
    if (!project) return;
    const wasActive = this.currentViewSessionId === sessionId;
    this.historyError = '';
    try {
      await deleteConversation(this.tauri, { project, sessionId });
      this.conversations = this.conversations.filter((c) => c.session_id !== sessionId);
      if (sessionId === this.chat.lastKnownSessionId) this.chat.clearSessionTracking();
      if (wasActive) {
        this.chat.resetForNewConversation();
        await this.chat.init();
      }
    } catch (err) {
      this.log.error(`[chat] deleteConversation failed: ${String(err)}`);
      this.historyError = `Failed to delete conversation: ${err}`;
    } finally {
      this.cdr.markForCheck();
    }
  }

  protected retryStart(): void {
    void this.projectState.retry(this.chat.activeTabProject());
  }

  protected startStopped(): void {
    const project = this.chat.activeTabProject();
    if (project !== null) void this.projectState.ensureStarted(project);
  }

  protected closeActiveTab(): void {
    void this.chat.requestCloseTab(this.chat.activeTabId());
  }

  /**
   * Restarts the current conversation (⌘R, the session-ended banner). A tab holding content or a
   * streaming turn asks for confirmation first.
   */
  async newConversation(): Promise<void> {
    if (this.chat.isStreaming || this.chat.hasConversation()) {
      this.restartConfirmBody.set(
        this.chat.isStreaming
          ? 'The response in progress will be discarded.'
          : 'The current conversation will be discarded.'
      );
      this.restartConfirmOpen.set(true);
      this.cdr.markForCheck();
      return;
    }
    await this.resetConversation();
  }

  /**
   * User confirmed a harness or configuration change: closes the dialog and starts the new chat.
   */
  async onPairChangeConfirm(): Promise<void> {
    this.pairChangeOpen.set(false);
    await this.applyPairChange();
  }

  /** User dismissed the harness change dialog: the conversation stays as it is. */
  onPairChangeCancel(): void {
    this.pairChangeOpen.set(false);
    this.pendingSelection = null;
    this.cdr.markForCheck();
  }

  /** User chose to sign in again: opens the configurations of the project. */
  async onSignInConfirm(): Promise<void> {
    const project = this.chat.activeTabProject();
    this.signInDismissedFor.set(this.chatPair()?.configuration?.id ?? null);
    if (project) await this.router.navigateByUrl(projectSectionPath(project, 'llm'));
  }

  /** User left the sign-in dialog for later: the messages stay and the dialog stays closed. */
  onSignInDismiss(): void {
    this.signInDismissedFor.set(this.chatPair()?.configuration?.id ?? null);
  }

  /** User confirmed the restart: closes the dialog and performs the reset. */
  async onRestartConfirm(): Promise<void> {
    this.restartConfirmOpen.set(false);
    await this.resetConversation();
  }

  /** User dismissed the restart confirmation (Cancel, backdrop, or Esc): no reset. */
  onRestartCancel(): void {
    this.restartConfirmOpen.set(false);
    this.cdr.markForCheck();
  }

  protected onHarnessSelected(slug: string): void {
    const project = this.chat.activeTabProject();
    const harness = project ? this.pairs.choices(project).find((h) => h.slug === slug) : undefined;
    const first = harness?.models[0];
    if (harness && first) {
      this.requestPairChange(
        { harness: slug, model: first.model, configuration_id: first.configuration_id },
        harness.name,
        `A chat keeps its harness, so ${harness.name} starts a new chat in this tab.`
      );
    }
  }

  protected onPairSelected(choice: ModelChoice): void {
    const pair = this.chatPair();
    if (pair) {
      this.requestPairChange(
        { harness: pair.harness, model: choice.model, configuration_id: choice.configuration_id },
        choice.configuration_name,
        `A chat keeps its configuration, so ${choice.configuration_name} starts a new chat in this tab.`
      );
    }
  }

  private requestPairChange(selection: ChatSelection, targetName: string, reason: string): void {
    this.pendingSelection = selection;
    this.pairChangeError.set('');
    if (this.chat.hasConversation()) {
      this.pairChangeTitle.set(`Start a new chat with ${targetName}?`);
      this.pairChangeBody.set(`${reason} This conversation stays in the history.`);
      this.pairChangeOpen.set(true);
      this.cdr.markForCheck();
    } else {
      void this.applyPairChange();
    }
  }

  private async applyPairChange(): Promise<void> {
    const selection = this.pendingSelection;
    const project = this.chat.activeTabProject();
    this.pendingSelection = null;
    if (!selection || !project) return;
    try {
      if (this.chatPair()?.configuration_id !== selection.configuration_id) {
        await setDefaultLlmPair(this.tauri, { project, pair: selection });
        await this.projectState.applyChanges(project, null, true);
      }
      this.chat.chooseSelection(selection);
      await this.resetConversation();
    } catch (err) {
      this.log.error(`[chat] pair change failed: ${err instanceof Error ? err.name : 'error'}`);
      this.pairChangeError.set(err instanceof Error ? err.message : String(err));
      this.cdr.markForCheck();
    }
  }

  /** Clears all chat + drawer state and re-runs the chat session bootstrap. */
  private async resetConversation(): Promise<void> {
    this.ui.closeSidebar();
    this.ui.closeMemory();
    this.closeWorkSteps();
    this.chat.resetForNewConversation();
    this.cdr.markForCheck();
    await this.chat.init();
    this.composer?.focusInput();
  }

  protected openWorkSteps(group: WorkStepsGroup): void {
    this.workStepsFocusError.set(group.errorCount > 0 && !group.running);
    this.workStepsTarget.set({ entryIndex: group.entryIndex });
  }

  protected closeWorkSteps(): void {
    this.workStepsTarget.set(null);
  }

  /** Flips the memory signal; data load is driven by the constructor effect. */
  toggleMemory(): void {
    this.ui.toggleMemory();
    this.cdr.markForCheck();
  }

  /** Fetches the active project's CLAUDE.md; surfaces backend errors via `memoryError` (parity with `historyError`). */
  async loadProjectMemory(): Promise<void> {
    this.memoryError = '';
    try {
      const project = this.chat.activeTabProject();
      if (!project) {
        this.projectMemory = '';
        return;
      }
      this.projectMemory = await getProjectMemory<string>(this.tauri, { project });
    } catch (err) {
      this.log.error(`[chat] loadProjectMemory failed: ${String(err)}`);
      this.projectMemory = '';
      this.memoryError = `Failed to load memory: ${err}`;
    }
    this.cdr.markForCheck();
  }

  /**
   * Intercept anchor clicks so http(s) links open in the system browser and other links do nothing.
   * @param event - the click event; preventDefault is called for every link except in-page fragments.
   */
  onLinkClick(event: MouseEvent): void {
    const target = (event.target as HTMLElement).closest('a');
    if (!target) return;

    const href = target.getAttribute('href');
    if (href === null || href.startsWith('#')) return;

    event.preventDefault();
    if (/^https?:/i.test(href)) {
      openUrl(this.tauri, { url: href });
    }
  }

  /** Tears down project-lifecycle subscriptions and saves the active tab's composer state. */
  ngOnDestroy(): void {
    this.chat.setChatViewOpen(false);
    this.saveOutgoingTabState(this.chat.activeTabId());
    if (this.unsubProjectReady) {
      this.unsubProjectReady();
      this.unsubProjectReady = null;
    }
    if (this.unsubAuthWatch) {
      this.unsubAuthWatch();
      this.unsubAuthWatch = null;
    }
    this.chat.setResumeDecider(null);
    this.contextOverflowResolve?.('fresh');
    this.contextOverflowResolve = null;
    this.contextOverflowOpen.set(false);
  }

  /** Resolves `'fresh'` on programmatic close (destroy or Esc), not just user choice. */
  promptResumeOrFresh(): Promise<'resume' | 'fresh'> {
    this.contextOverflowResolve?.('fresh');
    return new Promise<'resume' | 'fresh'>((resolve) => {
      this.contextOverflowResolve = resolve;
      this.contextOverflowOpen.set(true);
      this.cdr.markForCheck();
    });
  }

  /** Called when the user chooses "Resume anyway" in the context-overflow dialog. */
  onContextOverflowResume(): void {
    this.contextOverflowOpen.set(false);
    const resolve = this.contextOverflowResolve;
    this.contextOverflowResolve = null;
    resolve?.('resume');
  }

  /** Called when the user chooses "Start fresh" in the context-overflow dialog. */
  onContextOverflowFresh(): void {
    this.contextOverflowOpen.set(false);
    const resolve = this.contextOverflowResolve;
    this.contextOverflowResolve = null;
    resolve?.('fresh');
  }
}

function withStagedTranscript(text: string, staged: StagedTranscript | null): string {
  return staged ? `${text}\n\n${staged.markdown}` : text;
}
