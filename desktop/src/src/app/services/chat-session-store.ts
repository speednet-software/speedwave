import { computed, signal, type Signal } from '@angular/core';
import { warn as pluginLogWarn } from '@tauri-apps/plugin-log';
import { Clipboard } from '@angular/cdk/clipboard';
import { TauriService } from './tauri.service';
import {
  applyChatEffort,
  cancelQueuedMessage,
  clearModelPin,
  closeChatTab,
  getConversation,
  getConversationCost,
  getChatPair,
  getDefaultLlmPair,
  getEffortPin,
  getLlmConfig,
  getModelPin,
  getUsageForResponse,
  listLlmPairs,
  queueMessage,
  restoreModelPin,
  resumeConversation,
  retryLastTurn,
  sendMessage,
  setEffortPin,
  setModelPin,
  startChat,
  stopChat,
  submitQuestionAnswer,
  switchChatModel,
} from './tauri-commands.generated';
import { isTabWorking } from './tab-working';
import { ProjectStateService, type ProjectStart } from './project-state.service';
import { AnthropicModelsService } from './anthropic-models.service';
import { ClaudeControlService } from './claude-control.service';
import { HarnessService } from './harness.service';
import { PlanUsageService } from './plan-usage.service';
import { LoggerService } from './logger.service';
import { DEFAULT_ALIAS } from './model-picker.service';
import type { ClaudeContextUsage, ModelSwitchOutcome } from '../models/claude-control';
import { canonicalModelId } from '../models/model-picker';
import type { ChatSessionEventKind } from '../models/notifications';
import type { CardState } from '../models/chat-cards';
import type {
  ChatPair,
  ChatSelection,
  DefaultPair,
  HarnessChoice,
  ModelChoice,
} from '../models/llm-configuration';
import {
  isBlankOrSlashOnly,
  isControlShaped,
  type SlashService,
} from '../chat/slash/slash.service';
import { ComposerAttachments } from '../chat/composer/composer-attachments';
import { DEFAULT_FIND_STATE, escapeRegExp, type ChatFindState } from '../chat/find/chat-find';
import {
  DEFAULT_CONTEXT_TOKENS,
  isAnthropicKind,
  isLocalProvider,
  isTerminalCostSource,
  type LlmConfigResponse,
  type LlmProviderKind,
  type ResponseUsage,
} from '../models/llm';
import {
  DEFAULT_STATE_TREE,
  type ConversationEntryState,
  type ConversationStateTree,
  type MessageBlockState,
} from '../models/state-tree';
import { foldTaskPlan, type PlannedTask } from '../chat/task-plan/task-plan';
import {
  NO_AGENT_RUNS,
  agentRunsFromTranscript,
  foldAgents,
  sameAgents,
  withAgentActivity,
  withAgentStatus,
  type AgentRuns,
  type AgentView,
} from '../chat/agents/agents';
import {
  NO_WORKFLOW_RUNS,
  foldWorkflows,
  sameWorkflows,
  withWorkflowProgress,
  withWorkflowStatus,
  type WorkflowRuns,
  type WorkflowView,
} from '../chat/agents/workflows';
import {
  chatInputFromText,
  chatInputToBlocks,
  contextTokensFrom,
  watchdogErrorKind,
  type ChatInput,
  type ErrorBlockKind,
  type ChatMessage,
  type MessageBlock,
  type SessionStats,
  type StreamChunk,
  type ToolUseBlock,
  type NormalizedToolInput,
  type AskUserQuestionBlock,
  type AskUserQuestionItem,
  type RateLimitInfo,
  type EntryMeta,
  type TurnUsage,
  type QueuedMessage,
  type WireContentBlock,
  type ConversationTranscript,
  type HistoryMessageBlock,
  type StagedTranscript,
} from '../models/chat';

type StartOutcome = 'started' | 'skipped' | 'auth' | 'failed';

interface ConversationView extends LegacyStateSnapshot {
  subagentRuns: AgentRuns;
  workflowRuns: WorkflowRuns;
  totalOutputTokens: number;
  contextWindowSize: number | null;
  contextSnapshot: ClaudeContextUsage | null;
  queueAwaitingSession: boolean;
  initialized: boolean;
  lastKnownSessionId: string | null;
  optimisticSessionId: string | null;
  deferredEffort: string | null;
  pendingModelPick: ModelPick | null;
  pendingEffort: EffortPick | null;
  confirmedModel: string | null;
}

function emptyConversationView(): ConversationView {
  return {
    messages: [],
    currentBlocks: [],
    isStreaming: false,
    pendingQueue: null,
    sessionStats: null,
    model: '',
    subagentRuns: NO_AGENT_RUNS,
    workflowRuns: NO_WORKFLOW_RUNS,
    totalOutputTokens: 0,
    contextWindowSize: null,
    contextSnapshot: null,
    queueAwaitingSession: false,
    initialized: false,
    lastKnownSessionId: null,
    optimisticSessionId: null,
    deferredEffort: null,
    pendingModelPick: null,
    pendingEffort: null,
    confirmedModel: null,
  };
}

interface ProjectPick {
  project: string;
  request: number;
}

interface EffortPick extends ProjectPick {
  level: string;
}

interface ModelPick extends ProjectPick {
  wireId: string;
  routed: boolean;
  sel: ModelSelectionInput;
  clearsPin: boolean;
}

type SavedSelection =
  | { routed: false; model: string | null; pin: string | null }
  | { routed: true; model: string; contextTokens: number | null };

interface DroppedPickSave {
  pick: ModelPick;
  before: SavedSelection;
  savesAfter: number;
}

interface LaunchPair {
  model: string | null;
  selection?: ChatSelection;
}

type PinSave = { saved: true } | { saved: false; error: unknown };

export const NEW_CONVERSATION_FAILED =
  'Could not start a new chat. Open the chat tab to see why, then try again.';

export const NEW_CONVERSATION_BUSY = 'The chat session is still starting. Try again in a moment.';

export const NEW_CONVERSATION_NO_PROJECT = 'Open a project first.';

export const NEW_CONVERSATION_STREAMING =
  'The chat is still replying. Wait for it to finish, then try again.';

export const NEW_CONVERSATION_AUTH = 'Sign in to your LLM provider in Settings, then try again.';

export const SESSION_KEPT_MARKER = 'the running chat session was kept';

const TURN_CUT_OFF_MESSAGE = 'The response was interrupted when Speedwave stopped.';

function withoutSessionKeptMarker(message: string): string {
  return message.replace(`${SESSION_KEPT_MARKER}: `, '');
}

export const MODEL_SWITCH_NOT_APPLIED =
  'The containers were not restarted, so the model is not in use yet. Pick it again in a moment.';

export const MODEL_SWITCH_UNCONFIRMED =
  'The session did not confirm the model switch in time. The model is kept for the next sessions of this tab and may still apply to this one.';

/**
 * The composer error for a model switch the harness refused; the session keeps its model.
 * @param harness - Display name of the harness.
 * @param reason - The harness's own error text.
 */
export function modelSwitchRefused(harness: string, reason: string): string {
  return `${harness} did not switch the model, so this session keeps its model: ${reason}`;
}

const PAIR_NO_LONGER_AVAILABLE =
  'The model this tab was set to is no longer among the LLM configurations of the project, so the tab is back on the default for new chats.';

function pairNotSwitched(reason: string): string {
  return `The chat was not switched and keeps its earlier model: ${reason}`;
}

function backOnDefaultPair(reason: string): string {
  return `This tab is back on the default for new chats: ${reason}`;
}

/**
 * Returns null for anything but the two known backend phrasings.
 * @param raw - Raw error message from the backend.
 */
export function mapContextOverflowError(raw: string): string | null {
  if (/exceeds the available context size/i.test(raw) || /context length exceeded/i.test(raw)) {
    return 'This conversation’s history is larger than the selected model’s context window. Pick a model with a bigger window, or start a new conversation.';
  }
  return null;
}

const SESSION_EXPIRED_MESSAGE = 'Your claude.ai session expired. Sign in again in Settings.';

const CREDENTIALS_REJECTED_MESSAGE =
  'The provider rejected the credentials. Check the API key or provider settings.';

/**
 * Claude Code's own message points at `/login`, which doesn't apply here.
 * @param raw - Raw error message from the backend.
 * @param provider - Kind of the active provider.
 */
export function mapNotLoggedInError(raw: string, provider: LlmProviderKind | null): string | null {
  if (/not logged in/i.test(raw) || /not authenticated/i.test(raw)) {
    return rejectedCredentialsMessage(provider);
  }
  return null;
}

function rejectedCredentialsMessage(provider: LlmProviderKind | null): string {
  return provider === 'anthropic_oauth' ? SESSION_EXPIRED_MESSAGE : CREDENTIALS_REJECTED_MESSAGE;
}

/**
 * Gate predicate: the backend failure means the session is unauthenticated, so the UI
 * routes to auth_required (display mapping stays in `mapNotLoggedInError`).
 * @param msg - Raw error message from the backend.
 */
export function isNotAuthenticatedError(msg: string): boolean {
  return msg.includes('not authenticated');
}

/** Composer model-selector pick handed to `applyModelSelection` (Task 16 contract). */
export interface ModelSelectionInput {
  catalogId: string;
  wireId: string;
  providerId: string;
  kind: string;
  isDefault: boolean;
  contextTokens: number | null;
}

/**
 * Maximum parallel chat tabs. TS mirror of `speedwave_runtime::resources::MAX_CHAT_TABS`,
 * cross-read-tested by `max_chat_tabs_matches_ts_mirror`.
 */
export const MAX_CHAT_TABS = 10;

const CHUNK_ACCEPTED_OUTSIDE_TURN: Record<StreamChunk['chunk_type'], boolean> = {
  Text: false,
  Thinking: false,
  ToolStart: false,
  ToolInputDelta: false,
  ToolInputComplete: false,
  ToolResult: false,
  AskUserQuestion: false,
  Result: false,
  Error: false,
  SystemInit: true,
  ControlChip: false,
  RateLimit: true,
  UserMessageCommit: false,
  QueueDrained: true,
  TurnStarted: true,
  SubagentActivity: true,
  TaskStatus: true,
  WorkflowProgress: true,
};

/** Angular services and service-owned callbacks a `ChatSessionStore` needs. */
export interface ChatStoreDeps {
  tauri: TauriService;
  projectState: ProjectStateService;
  anthropicModels: AnthropicModelsService;
  control: ClaudeControlService;
  planUsage: PlanUsageService;
  harness: HarnessService;
  clipboard: Clipboard;
  log: LoggerService;
  slash: SlashService;
  /** Ensures the (service-owned, single per project) stream listener is set up. */
  ensureListeners: () => Promise<void>;
}

/** Per-tab chat session state and lifecycle; one instance per open tab. */
export class ChatSessionStore {
  /**
   * Builds a store bound to one chat tab.
   * @param tabId - Stable id sent on every session-scoped Tauri command.
   * @param project - The project of the tab, fixed when the tab opens.
   * @param deps - Injected services and service-owned callbacks.
   */
  constructor(
    readonly tabId: string,
    readonly project: string,
    private readonly deps: ChatStoreDeps
  ) {}

  readonly projectStart: Signal<ProjectStart> = computed(() =>
    this.deps.projectState.startOf(this.project)
  );

  private _messages: ChatMessage[] = [];
  /** Completed messages (immutable — replaced on each change). */
  get messages(): readonly ChatMessage[] {
    return this._messages;
  }

  private _currentBlocks: MessageBlock[] = [];
  /** Blocks accumulating during the current streaming assistant turn. */
  get currentBlocks(): readonly MessageBlock[] {
    return this._currentBlocks;
  }

  isStreaming = false;

  private _pendingQueue: QueuedMessage | null = null;
  private _queueAwaitingSession = false;
  private _startSlot: QueuedMessage | null = null;
  private readonly _returnedStartSlot = signal<string | null>(null);
  readonly returnedStartSlot: Signal<string | null> = this._returnedStartSlot.asReadonly();
  /** Public read-only accessor for the queued slot. */
  get pendingQueue(): QueuedMessage | null {
    return this._pendingQueue ?? this._startSlot;
  }

  private readonly _pendingModelPick = signal<ModelPick | null>(null);
  private _pendingEffort: EffortPick | null = null;
  private _effortRequest = 0;
  private _effortSave: Promise<void> = Promise.resolve();
  private _effortApply: Promise<void> = Promise.resolve();
  private _modelRequest = 0;
  private _savedModelRequest = 0;
  private _modelSaves = 0;
  private _modelSave: Promise<void> = Promise.resolve();
  private _modelApply: Promise<void> = Promise.resolve();
  private readonly _modelWork = new Set<Promise<unknown>>();
  private _launchedFor: { wireId: string; generation: number } | null = null;
  private _interruptedForRestart = false;
  private _confirmedModel: { catalogId: string; generation: number } | null = null;
  readonly pendingModelOverride: Signal<string | null> = computed(
    () => this._pendingModelPick()?.wireId ?? null
  );
  private readonly _deferredEffort = signal<string | null>(null);
  /** Effort level saved for new sessions that the live one did not confirm. */
  readonly deferredEffort: Signal<string | null> = this._deferredEffort.asReadonly();

  private releasePendingPicks(): void {
    void this.takePendingPicks();
  }

  private takePendingPicks(): Promise<void> {
    if (this.isStreaming) return Promise.resolve();
    const model = this._pendingModelPick();
    const effort = this._pendingEffort;
    this.clearPendingPicks();
    return this.takeReleasedPicks(model, effort);
  }

  private clearPendingPicks(): void {
    this._pendingModelPick.set(null);
    this._pendingEffort = null;
  }

  private dropPendingPicks(): void {
    const model = this._pendingModelPick();
    this.clearPendingPicks();
    if (model) void this.persistModelPick(model);
  }

  private detachPendingModelPick(): Promise<DroppedPickSave | null> {
    const pick = this._pendingModelPick();
    if (!pick) return Promise.resolve(null);
    this._pendingModelPick.set(null);
    let dropped: DroppedPickSave | null = null;
    const saving = this.persistModelPick(pick, async () => {
      const before = await this.readSavedSelection(pick);
      dropped = before && { pick, before, savesAfter: this._modelSaves + 1 };
    });
    return saving.then((saved) => (saved ? dropped : null));
  }

  private returnToKeptSession(
    view: ConversationView,
    droppedPick: Promise<DroppedPickSave | null>
  ): void {
    void this.chainModelSave(async () => {
      const dropped = await droppedPick;
      if (!dropped || dropped.savesAfter !== this._modelSaves) return;
      await this.writeSavedSelection(dropped.pick, dropped.before);
    });
    this.restoreConversationView(view);
  }

  private async readSavedSelection(pick: ModelPick): Promise<SavedSelection | null> {
    if (!pick.routed) {
      let pin: string | null = null;
      try {
        pin =
          (await getModelPin<string | null>(this.deps.tauri, {
            projectId: pick.project,
          })) ?? null;
      } catch (e: unknown) {
        this.deps.log.warn(`[chat-state] reading the saved model pin failed: ${String(e)}`);
      }
      return { routed: false, model: this._tabModel(), pin };
    }
    try {
      const config = await getLlmConfig<LlmConfigResponse>(this.deps.tauri, {
        project: pick.project,
      });
      const entry = config.providers?.find((p) => p.id === pick.sel.providerId);
      return entry?.model
        ? { routed: true, model: entry.model, contextTokens: entry.context_tokens ?? null }
        : null;
    } catch (e: unknown) {
      this.deps.log.warn(`[chat-state] reading the saved model selection failed: ${String(e)}`);
      return null;
    }
  }

  private async writeSavedSelection(pick: ModelPick, saved: SavedSelection): Promise<void> {
    if (!saved.routed) {
      this._tabModel.set(saved.model);
      try {
        await restoreModelPin(this.deps.tauri, {
          projectId: pick.project,
          model: saved.pin,
        });
      } catch (e: unknown) {
        this.deps.log.warn(`[chat-state] restoring the saved model pin failed: ${String(e)}`);
      }
      return;
    }
    try {
      await this.deps.anthropicModels.setProviderModel(
        pick.project,
        pick.sel.providerId,
        saved.model,
        saved.contextTokens
      );
    } catch (e: unknown) {
      this.deps.log.warn(
        `[chat-state] writing back the saved model selection failed: ${String(e)}`
      );
    }
  }

  private chainModelSave<T>(work: () => Promise<T>): Promise<T> {
    const run = this.trackModelWork(this._modelSave.then(work));
    this._modelSave = run.then(
      () => undefined,
      () => undefined
    );
    return run;
  }

  private trackModelWork<T>(work: Promise<T>): Promise<T> {
    this._modelWork.add(work);
    const done = (): void => {
      this._modelWork.delete(work);
    };
    work.then(done, done);
    return work;
  }

  private async modelPicksSettled(): Promise<void> {
    while (this._modelWork.size > 0) {
      await Promise.allSettled([...this._modelWork]);
    }
  }

  private async takeReleasedPicks(
    model: ModelPick | null,
    effort: EffortPick | null
  ): Promise<void> {
    const generation = this._sessionGeneration;
    if (model) await this.takeModelPick(model, true);
    if (effort && generation === this._sessionGeneration) {
      await this.applyEffortToConversation(effort);
    }
  }

  /**
   * Persists the effort pin, then applies it: queued while the chat is busy, sent to a live
   * conversation as an `apply_flag_settings` control request, else respawned.
   * @param level - One of `defaults::EFFORT_LEVELS`.
   */
  async applyEffortSelection(level: string): Promise<void> {
    const project = this.project;
    const effort: EffortPick = {
      level,
      request: ++this._effortRequest,
      project,
    };
    this._modelSelectionError.set('');
    const saving = this._effortSave.then(() => this.saveEffortPin(project, level));
    this._effortSave = saving.then(() => undefined);
    const outcome = await saving;
    if (!this.isCurrentEffortPick(effort)) return;
    if (outcome.saved) {
      await this.takeEffortPick(effort, true);
      return;
    }
    this.reportSelectionFailure('effort pin write-through', outcome.error);
    await this.applySavedPin(effort);
  }

  private async takeEffortPick(effort: EffortPick, respawnIdle: boolean): Promise<void> {
    if (this.chatBusy()) {
      this._pendingEffort = effort;
    } else if (this.hasLiveSession()) {
      await this.applyEffortToConversation(effort);
    } else if (respawnIdle) {
      await this.respawnIdleSession();
    }
  }

  private async respawnIdleSession(launchedFor: string | null = null): Promise<void> {
    this.resetForNewConversation();
    const generation = this._sessionGeneration;
    this._launchedFor = launchedFor === null ? null : { wireId: launchedFor, generation };
    this.initialized = true;
    const outcome = await this.startChatSession();
    if (outcome !== 'started' && this._launchedFor?.generation === generation) {
      this._launchedFor = null;
    }
  }

  private launchedFor(wireId: string): boolean {
    const launched = this._launchedFor;
    return (
      launched !== null &&
      launched.wireId === wireId &&
      launched.generation === this._sessionGeneration
    );
  }

  private isNewestOf(pick: ProjectPick, newest: number): boolean {
    return pick.request === newest;
  }

  private isNewestModelPick(pick: ModelPick): boolean {
    return this.isNewestOf(pick, this._modelRequest);
  }

  private isNewestSavedModelPick(pick: ModelPick): boolean {
    return this.isNewestOf(pick, this._savedModelRequest);
  }

  private async saveEffortPin(project: string | null, level: string): Promise<PinSave> {
    try {
      await setEffortPin(this.deps.tauri, { projectId: project ?? '', level });
      return { saved: true };
    } catch (error: unknown) {
      return { saved: false, error };
    }
  }

  private async applySavedPin(failed: EffortPick): Promise<void> {
    let pin: string | null;
    try {
      pin = await getEffortPin<string | null>(this.deps.tauri, {
        projectId: failed.project,
      });
    } catch (e: unknown) {
      this.deps.log.warn(`[chat-state] get_effort_pin failed: ${String(e)}`);
      return;
    }
    if (!pin || !this.isCurrentEffortPick(failed)) return;
    await this.takeEffortPick({ ...failed, level: pin }, false);
  }

  private chatBusy(): boolean {
    return this.isStreaming || this.sessionStartInFlightFromState();
  }

  private applyEffortToConversation(effort: EffortPick): Promise<void> {
    const applying = this._effortApply.then(() => this.sendEffortToSession(effort));
    this._effortApply = applying.catch(() => undefined);
    return applying;
  }

  private isCurrentEffortPick(effort: EffortPick): boolean {
    return this.isNewestOf(effort, this._effortRequest);
  }

  private async sendEffortToSession(effort: EffortPick): Promise<void> {
    if (!effort.project || !this.isCurrentEffortPick(effort)) return;
    if (this.chatBusy()) {
      this._pendingEffort = effort;
      return;
    }
    const generation = this._sessionGeneration;
    let applied = true;
    try {
      await applyChatEffort(this.deps.tauri, {
        project: effort.project,
        tabId: this.tabId,
        level: effort.level,
      });
    } catch (e: unknown) {
      applied = false;
      this.deps.log.warn(`[chat-state] apply_chat_effort failed: ${String(e)}`);
    }
    if (generation !== this._sessionGeneration || !this.isCurrentEffortPick(effort)) return;
    this._deferredEffort.set(applied ? null : effort.level);
  }

  /** Restarts the session so it launches with the deferred effort; a conversation's background tasks stop. */
  async restartForDeferredEffort(): Promise<void> {
    if (this.chatBusy() || this.newConversationBlockedReason()) return;
    const sessionId = this._lastKnownSessionId;
    if (sessionId !== null) {
      await this.resumeConversation(sessionId);
    } else {
      await this.respawnIdleSession();
    }
  }

  private readonly _modelSelectionError = signal('');
  readonly modelSelectionError: Signal<string> = this._modelSelectionError.asReadonly();

  private readonly _tabModel = signal<string | null>(null);
  /** Anthropic wire id this tab's spawns launch with; null = the project default. */
  readonly tabModel: Signal<string | null> = this._tabModel.asReadonly();

  private readonly _pickedModel = signal('');
  /** Catalog id of this tab's last composer pick (optimistic badge source). */
  readonly pickedModel: Signal<string> = this._pickedModel.asReadonly();

  private readonly _launchModel = signal<string | null>(null);
  /**
   * Model this tab's latest spawn launched with (override, else project pin, else `DEFAULT_ALIAS`);
   * null before the first spawn. Badge source until the session reports its model.
   */
  readonly launchModel: Signal<string | null> = this._launchModel.asReadonly();

  private readonly _selection = signal<ChatSelection | null>(null);
  private unconfirmedPick: { selection: ChatSelection | null; tabModel: string | null } | null =
    null;
  private readonly _chatPair = signal<ChatPair | null>(null);
  private readonly _pairError = signal('');

  readonly chatPair: Signal<ChatPair | null> = this._chatPair.asReadonly();
  readonly pairError: Signal<string> = this._pairError.asReadonly();

  /**
   * Pins the pair of the next start of this tab.
   * @param selection - the pair.
   */
  chooseSelection(selection: ChatSelection): void {
    this.unconfirmedPick ??= { selection: this._selection(), tabModel: this._tabModel() };
    this._pairError.set('');
    this._selection.set(selection);
    this._tabModel.set(selection.model ?? DEFAULT_ALIAS);
    this._pickedModel.set('');
  }

  /** Reads the pair of this tab. */
  async refreshChatPair(): Promise<void> {
    const project = this.project;
    if (!project) return;
    try {
      this._chatPair.set(
        await getChatPair<ChatPair | null>(this.deps.tauri, { project, tabId: this.tabId })
      );
    } catch (err) {
      this.deps.log.warn(
        `[chat-state] getChatPair failed: ${err instanceof Error ? err.name : 'error'}`
      );
    }
  }

  /**
   * Takes a composer model pick for this tab only (ADR-092): `set_model` on a live session, queued
   * while busy, else recorded for the respawn; routed picks keep the config write-through. The
   * Default row tracks the `default` alias and clears the project pin instead of writing it.
   * @param sel - Selected model triad emitted by the model selector.
   */
  async applyModelSelection(sel: ModelSelectionInput): Promise<void> {
    this._modelSelectionError.set('');
    this._pairError.set('');
    const project = this.project;
    const isAnthropic = sel.kind === 'anthropic_oauth' || sel.kind === 'anthropic_api_key';
    const clearsPin = isAnthropic && sel.isDefault;
    const pick: ModelPick = {
      wireId: clearsPin ? DEFAULT_ALIAS : sel.wireId,
      routed: !isAnthropic,
      project,
      request: ++this._modelRequest,
      sel,
      clearsPin,
    };
    this._pickedModel.set(sel.catalogId);
    await this.takeModelPick(pick, false);
  }

  private async resolveLaunchModel(): Promise<string | null> {
    if (this._tabModel() === null) {
      const project = this.project;
      if (project) {
        try {
          const { model } = await this.readProjectDefault(project);
          if (this._tabModel() === null) this._tabModel.set(model);
        } catch (err) {
          this.deps.log.debug(`[chat-state] launch model: get_model_pin failed: ${String(err)}`);
        }
      }
    }
    const model = this._tabModel();
    this._launchModel.set(model);
    return model;
  }

  private async readProjectDefault(
    project: string
  ): Promise<{ pair: DefaultPair | null; model: string }> {
    const [pair, pin] = await Promise.all([
      getDefaultLlmPair<DefaultPair | null>(this.deps.tauri, { project }),
      getModelPin<string | null>(this.deps.tauri, { projectId: project }),
    ]);
    return { pair, model: pair?.model ?? pin ?? DEFAULT_ALIAS };
  }

  private async persistModelPick(
    pick: ModelPick,
    beforeSave?: () => Promise<void>
  ): Promise<boolean> {
    const outcome = await this.chainModelSave(async () => {
      await beforeSave?.();
      return this.saveModelPick(pick);
    });
    if (outcome.saved) {
      this._savedModelRequest = Math.max(this._savedModelRequest, pick.request);
      return true;
    }
    if (this.isNewestModelPick(pick)) {
      this.reportSelectionFailure('model selection persist', outcome.error);
    }
    return false;
  }

  private async saveModelPick(pick: ModelPick): Promise<PinSave> {
    const sel = pick.sel;
    try {
      if (pick.routed) {
        await this.deps.anthropicModels.setProviderModel(
          pick.project,
          sel.providerId,
          sel.catalogId,
          sel.contextTokens
        );
      } else {
        this._tabModel.set(pick.wireId);
        await this.persistProjectDefault(pick);
      }
      this._modelSaves += 1;
      return { saved: true };
    } catch (error: unknown) {
      return { saved: false, error };
    }
  }

  private async persistProjectDefault(pick: ModelPick): Promise<void> {
    const projectId = pick.project;
    if (pick.clearsPin) {
      await clearModelPin(this.deps.tauri, { projectId });
    } else {
      await setModelPin(this.deps.tauri, { projectId, model: pick.wireId });
    }
  }

  private async takeModelPick(pick: ModelPick, released: boolean): Promise<void> {
    if (this.chatBusy()) {
      this._pendingModelPick.set(pick);
      return;
    }
    this._pendingModelPick.set(null);
    const toRunningProcess = released && (!pick.routed || this.hasConversation());
    if (this.hasLiveSession() || toRunningProcess) {
      await this.switchLiveModel(pick);
      return;
    }
    if (pick.routed && this.launchedFor(pick.wireId)) return;
    if (!(await this.persistModelPick(pick))) return;
    if (pick.routed && !(await this.rerenderContainersForModel(pick))) return;
    if (this.chatBusy() || this.hasLiveSession()) return;
    await this.respawnIdleSession(pick.routed && this.isNewestModelPick(pick) ? pick.wireId : null);
  }

  private switchLiveModel(pick: ModelPick): Promise<void> {
    const switching = this.trackModelWork(
      this._modelApply.then(() => this.sendModelToSession(pick))
    );
    this._modelApply = switching.catch(() => undefined);
    return switching;
  }

  private async sendModelToSession(pick: ModelPick): Promise<void> {
    if (!this.isNewestModelPick(pick)) return;
    const generation = this._sessionGeneration;
    const sameConversation = (): boolean => generation === this._sessionGeneration;
    this._launchedFor = null;
    let answer: ModelSwitchOutcome;
    try {
      answer = await switchChatModel<ModelSwitchOutcome>(this.deps.tauri, {
        project: pick.project,
        tabId: this.tabId,
        model: pick.wireId,
      });
    } catch (e: unknown) {
      if (!this.isNewestModelPick(pick)) return;
      const saved = await this.persistModelPick(pick);
      if (saved && sameConversation() && this.isNewestModelPick(pick)) {
        this.reportSelectionFailure('model switch', e);
      }
      return;
    }
    if (answer.outcome === 'refused') {
      this.deps.log.warn(`model switch to ${pick.wireId} refused: ${answer.reason}`);
      if (sameConversation()) this.takeBackRefusedPick(pick, answer.reason);
      return;
    }
    const saved = await this.persistModelPick(pick);
    if (!sameConversation()) return;
    if (answer.outcome === 'confirmed') {
      this._confirmedModel = { catalogId: pick.sel.catalogId, generation };
      this.appendControlChip('model', pick.wireId);
      this.notifyChange();
    } else if (saved && this.isNewestModelPick(pick)) {
      this._modelSelectionError.set(MODEL_SWITCH_UNCONFIRMED);
    }
  }

  private takeBackRefusedPick(pick: ModelPick, reason: string): void {
    if (!this.isNewestModelPick(pick)) return;
    this._modelSelectionError.set(modelSwitchRefused(this.deps.harness.name(), reason));
    const confirmed = this._confirmedModel;
    if (this._pickedModel() === pick.sel.catalogId) {
      this._pickedModel.set(
        confirmed !== null && confirmed.generation === this._sessionGeneration
          ? confirmed.catalogId
          : ''
      );
    }
  }

  private appendControlChip(command: string, argument: string, uuid?: string | null): void {
    if (command === 'model' && this.usesAnthropic()) this.forgetContextWindow();
    this._messages = [
      ...this._messages,
      {
        role: 'user',
        blocks: [{ type: 'chip', command, argument }],
        timestamp: Date.now(),
        ...(uuid ? { uuid, uuid_status: 'Committed' as const } : {}),
      },
    ];
  }

  private reportSelectionFailure(what: string, cause: unknown): void {
    const msg = cause instanceof Error ? cause.message : String(cause);
    this.deps.log.warn(`${what} failed: ${msg}`);
    this._modelSelectionError.set(msg);
  }

  private async rerenderContainersForModel(pick: ModelPick): Promise<boolean> {
    const outcome = await this.deps.projectState.applyChanges(pick.project, null, true);
    if (outcome === 'applied') return true;
    if (outcome === 'failed') {
      if (this.isNewestSavedModelPick(pick)) {
        this.reportSelectionFailure(
          'compose re-render for the picked model',
          this.deps.projectState.restartError
        );
      }
      return false;
    }
    if (this.isNewestSavedModelPick(pick)) {
      this._modelSelectionError.set(MODEL_SWITCH_NOT_APPLIED);
    }
    return false;
  }

  private hasLiveSession(): boolean {
    return this._lastKnownSessionId !== null;
  }

  private readonly _sessionStats = signal<SessionStats | null>(null);
  /** Session cost/usage stats from the most recent result. */
  get sessionStats(): SessionStats | null {
    return this._sessionStats();
  }
  readonly sessionStatsFromState: Signal<SessionStats | null> = this._sessionStats.asReadonly();

  /** Context tokens of the last main-chain API call; survives stream reset. */
  get lastContextTokens(): number | null {
    return this._lastContextTokens;
  }

  private _model = '';
  private _totalOutputTokens = 0;
  private _lastContextTokens: number | null = null;
  private _contextWindowSize: number | null = null;
  private _contextSnapshot: ClaudeContextUsage | null = null;
  private _currentProvider: string | null = null;
  private _activeKind: LlmProviderKind | null = null;

  private _persistedContextTokens: number | null = null;

  private _turnId = 0;
  /** Test-only read access. */
  get turnId(): number {
    return this._turnId;
  }

  private initialized = false;
  private readonly startingSessionSignal = signal(false);
  private get startingSession(): boolean {
    return this.startingSessionSignal();
  }
  private set startingSession(v: boolean) {
    this.startingSessionSignal.set(v);
  }
  private _sessionGeneration = 0;

  /** Durable session id; survives a container restart that nulls live stats. */
  private readonly lastKnownSessionIdSignal = signal<string | null>(null);
  private get _lastKnownSessionId(): string | null {
    return this.lastKnownSessionIdSignal();
  }
  private set _lastKnownSessionId(id: string | null) {
    this.lastKnownSessionIdSignal.set(id);
  }
  private _optimisticSessionId: string | null = null;
  private readonly resumeInProgressSignal = signal(false);
  private get _resumeInProgress(): boolean {
    return this.resumeInProgressSignal();
  }
  private set _resumeInProgress(v: boolean) {
    this.resumeInProgressSignal.set(v);
  }
  private _resumeDecider: (() => Promise<'resume' | 'fresh'>) | null = null;
  private _disposed = false;

  /** Durable session id (test/Component read). */
  get lastKnownSessionId(): string | null {
    return this._lastKnownSessionId;
  }
  /** Optimistic resume stamp (read by the view-session-id getter). */
  get optimisticSessionId(): string | null {
    return this._optimisticSessionId;
  }

  /**
   * Unregistering (null) makes overflow default to auto-resume.
   * @param cb - Decider callback, or null to unregister.
   */
  setResumeDecider(cb: (() => Promise<'resume' | 'fresh'>) | null): void {
    this._resumeDecider = cb;
  }

  /** Clears durable + optimistic session tracking (new conversation / delete). */
  clearSessionTracking(): void {
    this._lastKnownSessionId = null;
    this._optimisticSessionId = null;
  }

  /** Per-tab composer draft text (phase 3 wires this into the composer). */
  readonly composerDraft = signal('');
  /** Per-tab scroll offset restored when a background tab is reactivated (phase 3). */
  scrollPosition: number | null = null;
  private readonly _autoScrollRequested = signal(0);
  readonly autoScrollRequested: Signal<number> = this._autoScrollRequested.asReadonly();
  /** Per-tab plan-mode flag restored when a background tab is reactivated, or on a nav-rail remount. */
  readonly composerPlanMode = signal(false);
  readonly taskPlanExpanded = signal(false);
  readonly agentPanelExpanded = signal(false);
  private readonly _subagentRuns = signal<AgentRuns>(NO_AGENT_RUNS);
  private readonly _workflowRuns = signal<WorkflowRuns>(NO_WORKFLOW_RUNS);
  readonly composerAttachments = new ComposerAttachments();
  private readonly _stagedTranscript = signal<StagedTranscript | null>(null);
  readonly stagedTranscript: Signal<StagedTranscript | null> = this._stagedTranscript.asReadonly();
  readonly composerPromptDraft = signal('');
  /** Per-tab find-in-chat state (query, toggles, open flag, current match); the count comes from the DOM. */
  readonly find = signal<ChatFindState>(DEFAULT_FIND_STATE);

  /**
   * Opens this tab's find bar, replacing the query with `prefill` when given (escaped while the regex
   * toggle is on, so the selection is found as typed), and otherwise keeping the last query so a
   * reopen restores it.
   * @param prefill - The chat's current text selection, if any.
   */
  openFind(prefill = ''): void {
    this.find.update((s) => {
      if (!prefill) return { ...s, open: true };
      const query = s.regex ? escapeRegExp(prefill) : prefill;
      return { ...s, open: true, query, current: 0 };
    });
  }

  /** Hides this tab's find bar; the query and the toggles stay for the next open. */
  closeFind(): void {
    this.find.update((s) => ({ ...s, open: false }));
  }

  private readonly _authFailure = signal<'checking' | 'confirmed' | null>(null);
  readonly authFailed: Signal<boolean> = computed(() => this._authFailure() !== null);

  /** Re-enables input once the project is signed in again. */
  releaseAuthFailure(): void {
    if (this._authFailure() !== 'confirmed') return;
    this._authFailure.set(null);
    const id = this._lastKnownSessionId;
    if (id !== null) void this.resumeConversation(id);
  }

  private readonly _sessionEnded = signal(false);
  /** Set for a background tab whose backend session ended without this store driving it (phase 3 surfaces this). */
  readonly sessionEnded: Signal<boolean> = this._sessionEnded.asReadonly();

  /**
   * Whether a send with this many attachments resumes the session and leaves the draft in the composer.
   * @param attachmentCount - attachments in the draft.
   * @returns true when the composer must keep the draft.
   */
  holdsDraftOnSend(attachmentCount: number): boolean {
    return attachmentCount > 0 && this.resumesOnSend;
  }

  private get resumesOnSend(): boolean {
    return this._sessionEnded() && this._lastKnownSessionId !== null;
  }

  /**
   * Stages a transcript for this tab's next message.
   * @param transcript - The transcript to stage.
   */
  stageTranscript(transcript: StagedTranscript): void {
    this._stagedTranscript.set(transcript);
  }

  /**
   * Drops the staged transcript, or only `sent` while it is still the staged one.
   * @param sent - The transcript a send took.
   */
  unstageTranscript(sent?: StagedTranscript): void {
    if (sent && this._stagedTranscript() !== sent) return;
    this._stagedTranscript.set(null);
  }

  private readonly _turnCutOffSession = signal<string | null>(null);

  /**
   * Records that the app stopped a turn of a saved session, so its resume shows the mark.
   * @param sessionId - The session whose turn was cut off.
   */
  expectTurnCutOff(sessionId: string): void {
    this._turnCutOffSession.set(sessionId);
  }

  private markTurnCutOff(): void {
    this._turnCutOffSession.set(null);
    this._messages = [
      ...this._messages,
      {
        role: 'assistant',
        blocks: [{ type: 'error', content: TURN_CUT_OFF_MESSAGE, kind: 'generic' }],
        timestamp: Date.now(),
      },
    ];
    this.notifyChange();
  }

  /** Marks that this tab's backend session ended while it was not the active tab; a streaming turn is finalized as interrupted. */
  markSessionEnded(): void {
    this._sessionEnded.set(true);
    if (this.isStreaming) this.finalizeInterruptedTurn();
  }

  private readonly _unseenEvent = signal<ChatSessionEventKind | null>(null);
  /** The latest session event this tab raised while the user was not looking at it; null once seen. */
  readonly unseenEvent: Signal<ChatSessionEventKind | null> = this._unseenEvent.asReadonly();
  private _interruptedTurn: number | null = null;

  /**
   * Records a session event the user has not seen yet; a later one replaces it. A tab without a
   * conversation gets no mark, and neither does the end of an interrupted turn.
   * @param kind - What happened in the session.
   */
  markUnseen(kind: ChatSessionEventKind): void {
    if (!this.hasConversation()) return;
    if (kind !== 'awaiting_input' && this._interruptedTurn === this._turnId) {
      this._interruptedTurn = null;
      return;
    }
    this._unseenEvent.set(kind);
  }

  /** Clears the unseen mark once the user looks at this tab. */
  markSeen(): void {
    this._unseenEvent.set(null);
  }

  private readonly _titledSession = signal<{ sessionId: string; title: string | null } | null>(
    null
  );
  readonly title: Signal<string | null> = computed(() => {
    const titled = this._titledSession();
    const sessionId = this._sessionStats()?.session_id;
    return titled && sessionId && titled.sessionId === sessionId ? titled.title : null;
  });

  /**
   * Records the title announced for a session.
   * @param sessionId - The session the title belongs to.
   * @param title - The title.
   */
  applyTitle(sessionId: string, title: string | null): void {
    this._titledSession.set({ sessionId, title });
  }

  private readonly _state = signal<ConversationStateTree>({ ...DEFAULT_STATE_TREE });
  readonly state: Signal<ConversationStateTree> = this._state.asReadonly();

  /** Re-reads the plan limits and the context usage on demand (the usage popover opened). */
  refreshUsage(): Promise<void> {
    return this.refreshControlData();
  }

  /** Re-reads plan limits and context usage from the live session's control channel. */
  async refreshControlData(): Promise<void> {
    if (this._activeKind === null) await this.refreshLlmConfigCache();
    const project = this.project;
    if (project) {
      if (this._activeKind === 'anthropic_oauth' && this.deps.harness.reports('plan_limits')) {
        void this.deps.planUsage.refresh(project);
      }
      if (
        this._activeKind &&
        isAnthropicKind(this._activeKind) &&
        this.deps.harness.reports('control_channel')
      ) {
        void this.refreshContextUsage(project);
      }
    }
  }

  private async refreshContextUsage(project: string): Promise<void> {
    const generation = this._sessionGeneration;
    const usage = await this.deps.control.contextUsage(project, this.tabId);
    if (generation !== this._sessionGeneration) return;
    if (project !== this.project) return;
    this._contextSnapshot = usage;
    if (usage) this._contextWindowSize = usage.max_tokens;
    const cur = this._sessionStats();
    if (!cur && !usage) return;
    this._sessionStats.set({
      session_id: this._lastKnownSessionId ?? '',
      total_cost: null,
      total_output_tokens: 0,
      ...cur,
      context: usage ?? undefined,
      context_window_size: this._contextWindowSize,
    });
    this.notifyChange();
  }

  private usesAnthropic(): boolean {
    if (this._activeKind !== null) return isAnthropicKind(this._activeKind);
    return this._currentProvider === 'anthropic';
  }

  private async recordRateLimit(info: RateLimitInfo): Promise<void> {
    if (this._activeKind === null) await this.refreshLlmConfigCache();
    const project = this.project;
    if (
      project &&
      this._activeKind === 'anthropic_oauth' &&
      this.deps.harness.reports('plan_limits')
    ) {
      this.deps.planUsage.recordSignal(project, info);
    }
  }

  readonly messagesFromState: Signal<readonly ChatMessage[]> = computed(() =>
    stateEntriesToChatMessages(this._state().entries)
  );

  readonly isStreamingFromState: Signal<boolean> = computed(() => this._state().is_streaming);

  readonly card: Signal<CardState> = computed(
    () => {
      const sessionId = this.lastKnownSessionIdSignal();
      const cutOff = sessionId !== null && sessionId === this._turnCutOffSession();
      return { sessionId, turnInProgress: this.isStreamingFromState() || cutOff };
    },
    {
      equal: (a, b) => a.sessionId === b.sessionId && a.turnInProgress === b.turnInProgress,
    }
  );

  readonly hasConversation: Signal<boolean> = computed(() => this._state().entries.length > 0);

  /**
   * Whether nothing happened in this tab yet.
   * @returns true while it has no session, no turn, no message and an empty composer.
   */
  isUntouched(): boolean {
    return (
      !this.initialized &&
      this._lastKnownSessionId === null &&
      this._optimisticSessionId === null &&
      !this.chatBusy() &&
      this._messages.length === 0 &&
      this.pendingQueue === null &&
      this.composerDraft() === '' &&
      this.composerPromptDraft() === '' &&
      this.composerAttachments.records().length === 0 &&
      this._stagedTranscript() === null
    );
  }

  readonly newConversationBlockedReason: Signal<string> = computed(() => {
    if (this.isStreamingFromState()) return NEW_CONVERSATION_STREAMING;
    if (this.resumeInProgressSignal() || this.startingSessionSignal()) return NEW_CONVERSATION_BUSY;
    return projectBlockedReason(this.deps.projectState, this.project);
  });

  readonly sessionStartInFlightFromState: Signal<boolean> = computed(
    () => this.startingSessionSignal() || this.resumeInProgressSignal()
  );

  private readonly firstStartDueSignal = signal(false);
  private readonly restartResumesSignal = signal(0);

  /** Whether a chat session for the active project is on its way: a start, a resume or a restart. */
  readonly sessionAwaitedFromState: Signal<boolean> = computed(
    () =>
      this.sessionStartInFlightFromState() ||
      this.deps.projectState.restartsOf(this.project) ||
      this.firstStartDueSignal() ||
      this.restartResumesSignal() > 0
  );

  private readonly _loadingTranscript = signal<boolean>(false);
  readonly loadingTranscriptFromState: Signal<boolean> = this._loadingTranscript.asReadonly();

  /** Mark the start of a transcript fetch (shows the loader). */
  beginTranscriptLoad(): void {
    this._loadingTranscript.set(true);
  }

  /** Mark the end of a transcript fetch (hides the loader). */
  endTranscriptLoad(): void {
    this._loadingTranscript.set(false);
  }

  /** Mark a resume's session start in flight until the returned function runs. */
  beginStartingSession(): () => void {
    this.startingSession = true;
    this._sessionGeneration += 1;
    return () => {
      this.startingSession = false;
    };
  }

  readonly retryEnabled: Signal<boolean> = computed(() => {
    const tree = this._state();
    if (tree.is_streaming || !tree.session_id) return false;
    return findRetryAnchorIn(tree.entries, 'committed') !== null;
  });

  readonly currentBlocksFromState: Signal<readonly MessageBlock[]> = computed(() => {
    const entries = this._state().entries;
    const last = entries[entries.length - 1];
    if (!last || last.role !== 'assistant') return [];
    if (last.uuid_status === 'committed' || last.meta !== null) return [];
    return stateBlocksToMessageBlocks(last.blocks);
  });

  readonly pendingQueueFromState: Signal<QueuedMessage | null> = computed(
    () => this._state().pending_queue
  );

  private readonly toolCalls = computed(() =>
    this._state().entries.flatMap((entry) =>
      entry.blocks.flatMap((b) => (b.kind === 'tool_use' ? [b] : []))
    )
  );

  readonly taskPlan: Signal<readonly PlannedTask[] | null> = computed(() =>
    foldTaskPlan(this.toolCalls())
  );

  private readonly agentViews: Signal<readonly AgentView[]> = computed(
    () => foldAgents(this.toolCalls(), this._subagentRuns()),
    { equal: sameAgents }
  );

  /**
   * Whether the tab has a response in progress or a running agent.
   */
  isWorking(): boolean {
    return isTabWorking(this.isStreaming, this.agentViews());
  }

  readonly agentsById: Signal<ReadonlyMap<string, AgentView>> = computed(
    () => new Map(this.agentViews().map((a) => [a.id, a]))
  );

  readonly workflowsById: Signal<ReadonlyMap<string, WorkflowView>> = computed(
    () => foldWorkflows(this.toolCalls(), this._workflowRuns()),
    { equal: sameWorkflows }
  );

  readonly agentPanel: Signal<readonly AgentView[]> = computed(
    () => {
      if (this._sessionEnded()) return [];
      const inTurn = new Set(
        this.currentBlocksFromState().flatMap((b) =>
          b.type === 'tool_use' ? [b.tool.tool_id] : []
        )
      );
      return this.agentViews().filter((a) => a.status === 'running' || inTurn.has(a.id));
    },
    { equal: sameAgents }
  );

  /**
   * Test-only setter for private backing fields; rebuilds the state tree so derived signals see it.
   * @param state - Partial state to merge into the store.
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
    if (state.messages !== undefined) this._messages = state.messages;
    if (state.currentBlocks !== undefined) this._currentBlocks = state.currentBlocks;
    if (state.sessionStats !== undefined) this._sessionStats.set(state.sessionStats);
    if (state.pendingQueue !== undefined) this._pendingQueue = state.pendingQueue;
    this.notifyChange();
  }

  private recordTypedModelCommand(text: string): void {
    const match = /^\/model\s+(\S+)$/.exec(text.trim());
    if (!match) return;
    void this.persistTypedModelDefault(match[1]);
  }

  private async persistTypedModelDefault(model: string): Promise<void> {
    const projectId = this.project ?? '';
    if (model === DEFAULT_ALIAS) {
      this._tabModel.set(DEFAULT_ALIAS);
      try {
        await clearModelPin(this.deps.tauri, { projectId });
      } catch (err: unknown) {
        this.deps.log.warn(
          `[chat-state] typed /model project default persist failed: ${String(err)}`
        );
      }
      return;
    }
    try {
      await restoreModelPin(this.deps.tauri, { projectId, model });
      this._tabModel.set(model);
    } catch (err: unknown) {
      this.deps.log.warn(`[chat-state] typed /model rejected: ${String(err)}`);
    }
  }

  private notifyChange(): void {
    this.rebuildStateTree();
  }

  private rebuildStateTree(): void {
    this._state.set(
      buildStateTreeFromLegacy({
        messages: this._messages,
        currentBlocks: this._currentBlocks,
        isStreaming: this.isStreaming,
        pendingQueue: this.pendingQueue,
        sessionStats: this._sessionStats(),
        model: this._model,
      })
    );
  }

  /** Ensures the stream listener runs exactly once. Waits for project ready before starting chat. */
  async init(): Promise<void> {
    if (!this.project) return;
    this.deps.log.debug(`[chat-state] init: initialized=${this.initialized}`);
    this.firstStartDueSignal.set(!this.initialized);
    try {
      await this.deps.ensureListeners();
      if (!this.initialized) {
        this.initialized = true;
        if (this.deps.projectState.statusOf(this.project) === 'ready') {
          void this.startChatSession();
        } else {
          const gen = this._sessionGeneration;
          const unsub = this.deps.projectState.onProjectReady((ready) => {
            if (ready !== this.project) return;
            unsub();
            if (gen !== this._sessionGeneration) return;
            void this.startChatSession();
          });
          void this.deps.projectState.ensureStarted(this.project);
        }
      } else if (!this.isStreaming) {
        void this.reconcileFooterCost(this.latestAssistantUuid());
      }
    } finally {
      this.firstStartDueSignal.set(false);
    }
  }

  /** Starts a backend chat session unless a resume or another start already owns it. */
  async startChatSession(): Promise<StartOutcome> {
    if (this._disposed) return 'skipped';
    const project = this.project;
    const current = (gen: number): boolean => gen === this._sessionGeneration;
    if (this._resumeInProgress || this._lastKnownSessionId) {
      this.deps.log.debug('[chat-state] startChatSession: skipped (resume owns the session)');
      return 'skipped';
    }
    if (project && !this.startingSession) {
      this.startingSession = true;
      this._deferredEffort.set(null);
      const gen = this._sessionGeneration;
      this.deps.log.debug(`[chat-state] startChatSession: project=${project}`);
      let outcome: StartOutcome = 'failed';
      try {
        if (this._modelWork.size > 0) await this.modelPicksSettled();
        await this.launchOnTabPair(project, gen, (pair) =>
          startChat(this.deps.tauri, { project, tabId: this.tabId, ...pair })
        );
        this.deps.log.debug('[chat-state] startChatSession: success');
        void this.refreshChatPair();
        outcome = current(gen) && !this._disposed ? 'started' : 'skipped';
      } catch (err) {
        if (!current(gen) || this._disposed) {
          this.deps.log.debug(
            `[chat-state] startChatSession: superseded, ignoring: ${String(err)}`
          );
          outcome = 'skipped';
        } else {
          const msg = String(err);
          if (isNotAuthenticatedError(msg)) {
            this.deps.projectState.setStatus(project, 'auth_required');
            this.notifyChange();
            outcome = 'auth';
          } else {
            this.deps.log.error(`[chat-state] Failed to start chat session: ${msg}`);
            this.deps.projectState.failStart(
              project,
              `Failed to start chat session: ${withoutSessionKeptMarker(msg)}`
            );
            this.notifyChange();
          }
        }
      } finally {
        if (gen === this._sessionGeneration) {
          this.startingSession = false;
        }
      }
      if (outcome === 'started') this.releaseForReadySession();
      else if (outcome !== 'skipped') {
        this.dropPendingPicks();
        this.returnStartSlot();
      }
      return outcome;
    }
    return 'skipped';
  }

  private async launchOnTabPair(
    project: string,
    generation: number,
    launch: (pair: LaunchPair) => Promise<unknown>
  ): Promise<void> {
    const current = (): boolean => generation === this._sessionGeneration && !this._disposed;
    try {
      const model = await this.resolveLaunchModel();
      const selection = this._selection();
      await launch(selection ? { model, selection } : { model });
      if (current()) this.unconfirmedPick = null;
    } catch (err) {
      const reason = current() ? await this.reasonToLeavePair(project, String(err)) : null;
      if (reason === null || !current()) throw err;
      this.leaveRefusedPair(reason);
      await this.launchOnTabPair(project, generation, launch);
    }
  }

  private async reasonToLeavePair(project: string, refusal: string): Promise<string | null> {
    if (isNotAuthenticatedError(refusal)) return null;
    return this.unconfirmedPick
      ? pairNotSwitched(withoutSessionKeptMarker(refusal))
      : this.reasonToLeaveConfirmedPair(project);
  }

  private async reasonToLeaveConfirmedPair(project: string): Promise<string | null> {
    const selection = this._selection();
    const tabModel = this._tabModel();
    let reason: string | null = null;
    try {
      const projectDefault = await this.readProjectDefault(project);
      const pair = selection ?? projectDefault.pair;
      const offDefault =
        selection !== null || (tabModel !== null && tabModel !== projectDefault.model);
      if (pair && offDefault) {
        const harnesses = await listLlmPairs<HarnessChoice[]>(this.deps.tauri, { project });
        const pinned = selection ? choicesNamed(harnesses, pair, selection.model ?? null) : [];
        const launched = choicesNamed(harnesses, pair, tabModel);
        const refused = [...pinned, ...launched].find((choice) => choice.unavailable);
        if (refused?.unavailable) reason = backOnDefaultPair(refused.unavailable.reason);
        else if (selection && pinned.length === 0) reason = PAIR_NO_LONGER_AVAILABLE;
      }
    } catch (err) {
      this.deps.log.warn(
        `[chat-state] reading the pairs of the project failed: ${err instanceof Error ? err.name : 'error'}`
      );
    }
    return reason;
  }

  private leaveRefusedPair(reason: string): void {
    const pick = this.unconfirmedPick;
    this.unconfirmedPick = null;
    this._selection.set(pick?.selection ?? null);
    this._tabModel.set(pick?.tabModel ?? null);
    this._pickedModel.set('');
    this._pairError.set(reason);
  }

  private async replaceConversation(): Promise<void> {
    await this.deps.ensureListeners();
    const blocked = this.isStreaming
      ? NEW_CONVERSATION_STREAMING
      : this.newConversationBlockedReason();
    if (blocked) throw new Error(blocked);
    const prior = this.captureConversationView();
    void this.detachPendingModelPick();
    this.resetForNewConversation();
    this.initialized = true;
    this._sessionGeneration += 1;
    const gen = this._sessionGeneration;
    const outcome = await this.startChatSession();
    if (outcome === 'started') return;
    if (gen === this._sessionGeneration) {
      this.initialized = false;
      this._lastKnownSessionId = prior.lastKnownSessionId;
      this._deferredEffort.set(prior.deferredEffort);
    }
    if (outcome === 'auth') throw new Error(NEW_CONVERSATION_AUTH);
    throw new Error(outcome === 'skipped' ? NEW_CONVERSATION_BUSY : NEW_CONVERSATION_FAILED);
  }

  /**
   * Accepts a plain string (text-only) or `ChatInput` with attachments.
   * @param input - Raw text or composer bundle.
   * @param displayText - Overrides the bubble's surface text (plan-mode prefix flow).
   */
  async sendMessage(input: string | ChatInput, displayText?: string): Promise<void> {
    const chatInput: ChatInput = typeof input === 'string' ? chatInputFromText(input) : input;
    const wireBlocks: WireContentBlock[] = chatInputToBlocks(chatInput);
    const hasContent = wireBlocks.length > 0;
    if (!hasContent || this.chatBusy()) return;
    if (chatInput.attachments.length === 0 && isBlankOrSlashOnly(chatInput.text)) return;
    this.deps.log.debug(`[chat-state] sendMessage: isStreaming=${this.isStreaming}`);
    if (this.resumesOnSend && this._lastKnownSessionId !== null) {
      await this.resumeForSend(this._lastKnownSessionId, chatInput, true);
      return;
    }

    const displayBlocks: MessageBlock[] = [];
    const surfaceText = displayText ?? chatInput.text;
    if (surfaceText.length > 0) {
      displayBlocks.push({ type: 'text', content: surfaceText });
    }
    for (const att of chatInput.attachments) {
      displayBlocks.push(
        att.kind === 'image'
          ? { type: 'image', media_type: att.mediaType, alt: att.filename }
          : { type: 'file', filename: att.filename, size_bytes: att.sizeBytes }
      );
    }
    const isControlSend = chatInput.attachments.length === 0 && isControlShaped(chatInput.text);
    if (isControlSend) this.recordTypedModelCommand(chatInput.text);
    this.openTurn(isControlSend ? null : displayBlocks);
    this.requestAutoScroll();
    this.notifyChange();

    const invokeArgs = { blocks: wireBlocks, displayText: surfaceText, tabId: this.tabId };
    const generation = this._sessionGeneration;
    const turnId = this._turnId;
    const project = this.project;
    const sameConversation = (): boolean =>
      this.isStreaming && generation === this._sessionGeneration && turnId === this._turnId;
    try {
      await this.deps.ensureListeners();
      await sendMessage(this.deps.tauri, invokeArgs);
    } catch (err) {
      const errStr = String(err);
      if (
        errStr.includes('session exited') ||
        errStr.includes('no active session') ||
        errStr.includes('Broken pipe')
      ) {
        if (this._disposed) {
          this.isStreaming = false;
          this.notifyChange();
          return;
        }
        try {
          if (!sameConversation()) return;
          if (this._lastKnownSessionId !== null) {
            this.isStreaming = false;
            this._sessionEnded.set(true);
            await this.resumeForSend(this._lastKnownSessionId, chatInput, false);
            return;
          }
          if (!sameConversation()) return;
          if (this.sessionStartInFlightFromState()) {
            this.isStreaming = false;
            this._messages = [
              ...this._messages,
              {
                role: 'assistant',
                blocks: [
                  {
                    type: 'error',
                    content:
                      'Session is still starting (containers may be restarting). Please try again in a moment.',
                  },
                ],
                timestamp: Date.now(),
              },
            ];
            this.notifyChange();
            return;
          }
          this.startingSession = true;
          this._deferredEffort.set(null);
          try {
            if (this._modelWork.size > 0) await this.modelPicksSettled();
            await this.launchOnTabPair(project, generation, (pair) =>
              startChat(this.deps.tauri, { project, tabId: this.tabId, ...pair })
            );
          } finally {
            if (generation === this._sessionGeneration) this.startingSession = false;
          }
          if (this._disposed) {
            this.isStreaming = false;
            this.notifyChange();
            return;
          }
          if (!sameConversation()) return;
          this.takeStartSlot();
          await sendMessage(this.deps.tauri, invokeArgs);
          return;
        } catch (retryErr) {
          if (this._disposed) {
            this.isStreaming = false;
            this.notifyChange();
            return;
          }
          const retryMsg = String(retryErr);
          if (isNotAuthenticatedError(retryMsg)) {
            this.deps.projectState.setStatus(project, 'auth_required');
            if (!sameConversation()) return;
            this.isStreaming = false;
            this.notifyChange();
            return;
          }
          if (!sameConversation()) return;
          this.isStreaming = false;
          this._messages = [
            ...this._messages,
            {
              role: 'assistant',
              blocks: [
                {
                  type: 'error',
                  content: `Failed to restart session: ${withoutSessionKeptMarker(retryMsg)}`,
                },
              ],
              timestamp: Date.now(),
            },
          ];
          this.notifyChange();
          return;
        }
      }
      if (!sameConversation()) return;
      this.isStreaming = false;
      this._messages = [
        ...this._messages,
        {
          role: 'assistant',
          blocks: [{ type: 'error', content: `Failed to send message: ${err}` }],
          timestamp: Date.now(),
        },
      ];
      this.notifyChange();
    }
  }

  private async resumeForSend(
    sessionId: string,
    input: ChatInput,
    composerKeepsDraft: boolean
  ): Promise<void> {
    const carriesAttachments = input.attachments.length > 0;
    if (!carriesAttachments) {
      this._startSlot = { text: input.text, queued_at: Date.now() };
      this._returnedStartSlot.set(null);
      this.notifyChange();
    }
    const resumed = await this.resumeConversation(sessionId);
    if (!carriesAttachments || composerKeepsDraft) return;
    if (resumed) this.returnTextWithoutAttachments(input.text);
    else if (input.text) this._returnedStartSlot.set(input.text);
  }

  private returnTextWithoutAttachments(text: string): void {
    if (text) this._returnedStartSlot.set(text);
    this.loadMessages([
      ...this.messagesFromState(),
      {
        role: 'assistant',
        blocks: [
          {
            type: 'error',
            content:
              'The session had ended and was resumed. The message was not sent because its attachments cannot be resent automatically. Attach them again and send.',
          },
        ],
        timestamp: Date.now(),
      },
    ]);
  }

  private requestAutoScroll(): void {
    this._autoScrollRequested.update((n) => n + 1);
  }

  /**
   * Records one slot's answer for a multi-question AskUserQuestion block.
   * @param toolUseId - Tool_use_id of the AskUserQuestion control_request.
   * @param questionIdx - Slot index being answered (0-based).
   * @param value - Chosen value (multi-select labels pre-joined with `", "`).
   */
  async submitAnswer(toolUseId: string, questionIdx: number, value: string): Promise<void> {
    const capturedTurn = this._turnId;

    let prevIndex: number | null = null;

    this._currentBlocks = this._currentBlocks.map((b) => {
      if (b.type !== 'ask_user' || b.question.tool_id !== toolUseId) return b;
      const answers = b.question.answers.slice();
      if (questionIdx < 0 || questionIdx >= answers.length) return b;
      prevIndex = b.question.current_index;
      answers[questionIdx] = value;
      const nextNull = answers.findIndex((a) => a === null);
      const nextIndex = nextNull === -1 ? answers.length : nextNull;
      return {
        ...b,
        question: { ...b.question, answers, current_index: nextIndex },
      };
    });
    this.notifyChange();

    try {
      await submitQuestionAnswer(this.deps.tauri, {
        toolUseId,
        questionIdx,
        answer: value,
        tabId: this.tabId,
      });
    } catch (err) {
      if (capturedTurn !== this._turnId) {
        this.deps.log.debug(
          `[chat-state] submitAnswer: suppressing error after stop: ${String(err)}`
        );
        return;
      }
      this.isStreaming = false;
      const indexBeforeMutation = prevIndex ?? questionIdx;
      this._currentBlocks = this._currentBlocks.map((b) => {
        if (b.type !== 'ask_user' || b.question.tool_id !== toolUseId) return b;
        const answers = b.question.answers.slice();
        if (questionIdx < 0 || questionIdx >= answers.length) return b;
        answers[questionIdx] = null;
        return {
          ...b,
          question: { ...b.question, answers, current_index: indexBeforeMutation },
        };
      });
      this._currentBlocks = [
        ...this._currentBlocks,
        { type: 'error', content: `Failed to send answer: ${err}` },
      ];
      this.notifyChange();
    }
  }

  private finalizeInterruptedTurn(): void {
    this._turnId += 1;
    this._interruptedTurn = this._turnId;
    this.isStreaming = false;
    const keptBlocks = interruptRunningTools(
      this._currentBlocks.filter((b) => b.type !== 'ask_user')
    );
    if (keptBlocks.length > 0) {
      this._messages = [
        ...this._messages,
        { role: 'assistant', blocks: keptBlocks, timestamp: Date.now() },
      ];
    }
    this._currentBlocks = [];
    this.notifyChange();
  }

  /**
   * Stops the current Claude turn (no-op when not streaming). Resets UI state
   * synchronously to re-enable input, then fires the backend stop in background.
   */
  async stopConversation(): Promise<void> {
    if ((await this.interruptTurn()) && !this.deps.projectState.restartInFlightOf(this.project)) {
      this.releasePendingPicks();
    }
  }

  private async interruptTurn(): Promise<boolean> {
    if (!this.isStreaming) return false;

    this.finalizeInterruptedTurn();

    try {
      await stopChat(this.deps.tauri, { tabId: this.tabId });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (msg.includes('no active session')) {
        this.deps.log.debug(`[chat-state] stopConversation: backend already idle: ${msg}`);
        return false;
      }
      this.deps.log.error(`[chat-state] stopConversation: invoke failed: ${msg}`);
      this._messages = [
        ...this._messages,
        {
          role: 'assistant',
          blocks: [
            {
              type: 'error',
              content: `Stop failed — the current turn may still be running. ${msg}`,
            },
          ],
          timestamp: Date.now(),
        },
      ];
      this.notifyChange();
      return false;
    }
    return true;
  }

  /**
   * Takes a chunk routed to this tab and drops it when the store cannot use it right now.
   * @param chunk - The stream chunk addressed to this tab.
   */
  receiveChunk(chunk: StreamChunk): void {
    if (this.sessionStartInFlightFromState()) return;
    if (!this.isStreaming && !CHUNK_ACCEPTED_OUTSIDE_TURN[chunk.chunk_type]) return;
    this.handleStreamChunk(chunk);
  }

  /**
   * Processes a streaming chunk from the Claude subprocess.
   * Uses immutable updates: currentBlocks is replaced on every mutation.
   * @param chunk - The stream chunk to handle.
   */
  handleStreamChunk(chunk: StreamChunk): void {
    let changed = true;
    switch (chunk.chunk_type) {
      case 'Text':
        this.isStreaming = true;
        this._currentBlocks = appendOrCreateTextBlock(this._currentBlocks, chunk.data.content);
        break;

      case 'Thinking':
        this.isStreaming = true;
        this._currentBlocks = appendOrCreateThinkingBlock(this._currentBlocks, chunk.data.content);
        break;

      case 'ToolStart': {
        const newTool: ToolUseBlock = {
          type: 'tool_use',
          tool_id: chunk.data.tool_id,
          tool_name: chunk.data.tool_name,
          tool_kind: chunk.data.kind,
          input: { kind: 'generic', raw_json: '' },
          status: 'running',
        };
        this._currentBlocks = [...this._currentBlocks, { type: 'tool_use', tool: newTool }];
        break;
      }

      case 'ToolInputDelta':
        this._currentBlocks = updateToolInput(
          this._currentBlocks,
          chunk.data.tool_id,
          chunk.data.partial_json
        );
        break;

      case 'ToolInputComplete': {
        const streamed = findToolBlock(this._currentBlocks, chunk.data.tool_id);
        if (!streamed) break;
        const streamedJson = streamedInputJson(streamed.input);
        if (
          jsonParseError(streamedJson) !== null &&
          !isNoArgumentTool(streamedJson, chunk.data.input)
        ) {
          this.deps.log.warn(
            `Tool input for "${streamed.tool_name}" (${streamed.tool_id}) was incomplete after ` +
              `streaming (${streamedJson.length} chars); replaced with the complete input ` +
              `from the assistant message`
          );
        }
        this._currentBlocks = replaceToolInput(
          this._currentBlocks,
          chunk.data.tool_id,
          chunk.data.input
        );
        break;
      }

      case 'ToolResult': {
        this._currentBlocks = completeToolBlock(this._currentBlocks, chunk.data);
        const finished = findToolBlock(this._currentBlocks, chunk.data.tool_id);
        const finishedJson = finished ? streamedInputJson(finished.input) : '';
        const parseError = finished?.input.kind === 'generic' ? jsonParseError(finishedJson) : null;
        if (finished && parseError !== null) {
          this.deps.log.warn(
            `Failed to parse tool input for "${finished.tool_name}" (${finished.tool_id}, ` +
              `${finishedJson.length} chars, ${parseError}, ` +
              `ends with closing bracket: ${/[}\]]$/.test(finishedJson.trimEnd())})`
          );
        }
        break;
      }

      case 'AskUserQuestion': {
        const askBlock: AskUserQuestionBlock = {
          tool_id: chunk.data.tool_id,
          questions: chunk.data.questions,
          current_index: chunk.data.current_index,
          answers: chunk.data.questions.map(() => null),
        };
        this._currentBlocks = [...this._currentBlocks, { type: 'ask_user', question: askBlock }];
        break;
      }

      case 'SystemInit':
        if (chunk.data.model) {
          this._model = chunk.data.model;
          this._confirmedModel = null;
        }
        if (chunk.data.session_id) {
          this.seedSessionId(chunk.data.session_id);
          void this.flushDeferredQueue(chunk.data.session_id);
        }
        if (chunk.data.slash_commands) {
          this.deps.slash.setSessionCommands(this.tabId, chunk.data.slash_commands);
        }
        break;

      case 'ControlChip': {
        const { command, argument, uuid } = chunk.data;
        this.appendControlChip(command, argument, uuid);
        break;
      }

      case 'RateLimit':
        void this.recordRateLimit(chunk.data);
        break;

      case 'Result': {
        if (chunk.data.result_text) {
          const hasStreamedText = this._currentBlocks.some((b) => b.type === 'text');
          if (!hasStreamedText) {
            this._currentBlocks = [
              ...this._currentBlocks,
              { type: 'text', content: chunk.data.result_text },
            ];
          }
        }
        const resolvedModel = chunk.data.model ?? (this._model || undefined);
        const meta = buildEntryMeta(
          chunk.data,
          resolvedModel,
          isLocalProvider(this._currentProvider)
        );
        if (this._currentBlocks.length > 0) {
          const assistantUuid = chunk.data.assistant_uuid;
          const assistantEntry: ChatMessage = {
            role: 'assistant',
            blocks: interruptRunningTools(this._currentBlocks),
            timestamp: Date.now(),
            uuid: assistantUuid,
            uuid_status: assistantUuid ? 'Committed' : undefined,
          };
          if (meta) {
            assistantEntry.meta = meta;
          }
          this._messages = [...this._messages, assistantEntry];
          this._currentBlocks = [];
        }
        this.isStreaming = false;
        if (chunk.data.usage) {
          this._totalOutputTokens += chunk.data.usage.output_tokens;
        }
        this._contextWindowSize = this.resolveContextWindow(chunk.data.context_window_size);
        const livePreviewCost =
          !isLocalProvider(this._currentProvider) &&
          typeof chunk.data.total_cost === 'number' &&
          Number.isFinite(chunk.data.total_cost)
            ? chunk.data.total_cost
            : null;
        const contextUsage = chunk.data.context_usage ?? this._sessionStats()?.context_usage;
        this._sessionStats.set({
          session_id: chunk.data.session_id,
          total_cost: livePreviewCost,
          usage: chunk.data.usage,
          context_usage: contextUsage,
          model: resolvedModel,
          context: this._contextSnapshot ?? undefined,
          context_window_size: this._contextWindowSize,
          total_output_tokens: this._totalOutputTokens,
        });
        if (chunk.data.session_id) {
          this._lastKnownSessionId = chunk.data.session_id;
          void this.flushDeferredQueue(chunk.data.session_id);
        }
        this.releasePendingPicks();
        if (contextUsage) {
          this._lastContextTokens = contextTokensFrom(contextUsage);
        }
        void this.reconcileFooterCost(chunk.data.assistant_uuid);
        void this.refreshControlData();
        break;
      }

      case 'UserMessageCommit': {
        const uuid = chunk.data.uuid;
        const idx = findLastUserIndexMissingUuid(this._messages);
        if (idx >= 0) {
          const updated: ChatMessage = {
            ...this._messages[idx],
            uuid,
            uuid_status: 'Committed',
          };
          this._messages = [
            ...this._messages.slice(0, idx),
            updated,
            ...this._messages.slice(idx + 1),
          ];
        }
        break;
      }

      case 'Error': {
        const errContent =
          mapContextOverflowError(chunk.data.content) ??
          mapNotLoggedInError(chunk.data.content, this._activeKind) ??
          chunk.data.content;
        const watchdogKind = watchdogErrorKind(errContent);
        this._currentBlocks = [
          ...interruptRunningTools(this._currentBlocks),
          {
            type: 'error',
            content: errContent,
            ...(watchdogKind !== undefined ? { kind: watchdogKind } : {}),
          },
        ];
        const errorMessage: ChatMessage = {
          role: 'assistant',
          blocks: [...this._currentBlocks],
          timestamp: Date.now(),
          ...(chunk.data.response_ids?.length
            ? { meta: { response_ids: chunk.data.response_ids } }
            : {}),
        };
        this._messages = [...this._messages, errorMessage];
        this._currentBlocks = [];
        this.isStreaming = false;
        if (chunk.data.turn_ended) this.releasePendingPicks();
        void this.refreshControlData();
        if (chunk.data.kind === 'authentication_failed') {
          void this.handleAuthenticationFailure(errorMessage);
        }
        break;
      }

      case 'TurnStarted':
        if (chunk.data.origin === 'user' || this.isStreaming) {
          changed = false;
        } else {
          this.openTurn([{ type: 'turn_origin', origin: chunk.data.origin }]);
        }
        break;

      case 'SubagentActivity': {
        const { parent_tool_id, tool_id, tool_name, kind, input } = chunk.data;
        this._subagentRuns.update((runs) =>
          withAgentActivity(runs, parent_tool_id, { tool_id, tool_name, kind, input })
        );
        changed = false;
        break;
      }

      case 'TaskStatus': {
        const { tool_id, status, summary } = chunk.data;
        this._subagentRuns.update((runs) => withAgentStatus(runs, tool_id, status, summary));
        this._workflowRuns.update((runs) => withWorkflowStatus(runs, tool_id, status));
        changed = false;
        break;
      }

      case 'WorkflowProgress': {
        const { tool_id, phases, agents } = chunk.data;
        this._workflowRuns.update((runs) => withWorkflowProgress(runs, tool_id, phases, agents));
        changed = false;
        break;
      }

      case 'QueueDrained': {
        this._pendingQueue = null;
        this._queueAwaitingSession = false;
        this.openTurn(
          isControlShaped(chunk.data.text) ? null : [{ type: 'text', content: chunk.data.text }]
        );
        break;
      }

      default:
        changed = false;
        break;
    }
    if (changed) this.notifyChange();
  }

  private async handleAuthenticationFailure(failed: ChatMessage): Promise<void> {
    this._authFailure.set('checking');
    await this.deps.projectState.retryAuth(this.project);
    if (this.deps.projectState.statusOf(this.project) !== 'auth_required') {
      this._authFailure.set(null);
      return;
    }
    if (this._activeKind === null) await this.refreshLlmConfigCache();
    this._authFailure.set('confirmed');
    const authBlock: MessageBlock = {
      type: 'error',
      content: rejectedCredentialsMessage(this._activeKind),
      kind: 'auth_required',
    };
    this._messages = this._messages.map((m) =>
      m === failed ? { ...m, blocks: [...m.blocks.slice(0, -1), authBlock] } : m
    );
    this.notifyChange();
    await this.stopBackendSession();
  }

  private async stopBackendSession(): Promise<void> {
    try {
      await closeChatTab(this.deps.tauri, { tabId: this.tabId });
    } catch (err) {
      this.deps.log.warn(
        `[chat-state] stopping the session after auth failure failed: ${String(err)}`
      );
    }
  }

  private openTurn(userBlocks: MessageBlock[] | null): void {
    if (userBlocks) {
      this._messages = [
        ...this._messages,
        { role: 'user', blocks: userBlocks, timestamp: Date.now() },
      ];
    }
    this.isStreaming = true;
    this._turnId += 1;
    this._currentBlocks = [];
  }

  private forgetContextWindow(): void {
    this._contextWindowSize = null;
    this._contextSnapshot = null;
    const cur = this._sessionStats();
    if (cur) this._sessionStats.set({ ...cur, context: undefined, context_window_size: null });
  }

  private captureConversationView(): ConversationView {
    return {
      subagentRuns: this._subagentRuns(),
      workflowRuns: this._workflowRuns(),
      messages: this._messages,
      currentBlocks: this._currentBlocks,
      isStreaming: this.isStreaming,
      sessionStats: this._sessionStats(),
      model: this._model,
      totalOutputTokens: this._totalOutputTokens,
      contextWindowSize: this._contextWindowSize,
      contextSnapshot: this._contextSnapshot,
      pendingQueue: this._pendingQueue,
      queueAwaitingSession: this._queueAwaitingSession,
      initialized: this.initialized,
      lastKnownSessionId: this._lastKnownSessionId,
      optimisticSessionId: this._optimisticSessionId,
      deferredEffort: this._deferredEffort(),
      pendingModelPick: this._pendingModelPick(),
      pendingEffort: this._pendingEffort,
      confirmedModel:
        this._confirmedModel?.generation === this._sessionGeneration
          ? this._confirmedModel.catalogId
          : null,
    };
  }

  private restoreConversationView(view: ConversationView): void {
    this._subagentRuns.set(view.subagentRuns);
    this._workflowRuns.set(view.workflowRuns);
    this._messages = [...view.messages];
    this._currentBlocks = [...view.currentBlocks];
    this.isStreaming = view.isStreaming;
    this._sessionStats.set(view.sessionStats);
    this._model = view.model;
    this._totalOutputTokens = view.totalOutputTokens;
    this._contextWindowSize = view.contextWindowSize;
    this._contextSnapshot = view.contextSnapshot;
    this._pendingQueue = view.pendingQueue;
    this._queueAwaitingSession = view.queueAwaitingSession;
    this.initialized = view.initialized;
    this._lastKnownSessionId = view.lastKnownSessionId;
    this._optimisticSessionId = view.optimisticSessionId;
    this._deferredEffort.set(view.deferredEffort);
    this._pendingModelPick.set(this._pendingModelPick() ?? view.pendingModelPick);
    this._pendingEffort ??= view.pendingEffort;
    this._confirmedModel =
      view.confirmedModel === null
        ? null
        : { catalogId: view.confirmedModel, generation: this._sessionGeneration };
    this.requestAutoScroll();
    this.notifyChange();
  }

  /** Clears all chat state to start a fresh conversation. */
  resetForNewConversation(): void {
    this.deps.log.debug('[chat-state] resetForNewConversation');
    this._sessionGeneration += 1;
    this.startingSession = false;
    this.dropPendingPicks();
    this.deps.slash.clearSession(this.tabId);
    this._sessionEnded.set(false);
    this.restoreConversationView(emptyConversationView());
  }

  /**
   * Replaces the current messages with a pre-loaded set (e.g. from a transcript).
   * @param msgs - The messages to load.
   */
  loadMessages(msgs: ChatMessage[]): void {
    this._messages = msgs;
    this.requestAutoScroll();
    this.notifyChange();
    void this.reconcileFooterCost(this.latestAssistantUuid());
  }

  private latestAssistantUuid(): string | undefined {
    return [...this._messages].reverse().find((m) => m.role === 'assistant' && m.uuid)?.uuid;
  }

  /**
   * Seeds the session id (resume or stream-start SystemInit) so retry / queue
   * can run before the first `Result`.
   * @param sessionId - Session uuid from a resume or a SystemInit chunk.
   */
  seedSessionId(sessionId: string): void {
    if (!sessionId) return;
    this._lastKnownSessionId = sessionId;
    const cur = this._sessionStats();
    if (cur?.session_id === sessionId) return;
    const seeded = this.resolveContextWindow(undefined);
    this._sessionStats.set({
      total_cost: null,
      context_window_size: seeded,
      total_output_tokens: 0,
      ...cur,
      session_id: sessionId,
    });
    this.notifyChange();
  }

  /**
   * Queue a message as the next turn (ADR-045); replace semantics. Before the first session id
   * (init not yet parsed), backend registration defers to {@link flushDeferredQueue} so an early queue is never dropped.
   * @param text - The message to queue.
   */
  async queueMessage(text: string): Promise<string | null> {
    if (!text) return null;
    if (this.sessionStartInFlightFromState() && !this.isStreaming) {
      const displaced = this.pendingQueue?.text ?? null;
      this._startSlot = { text, queued_at: Date.now() };
      this._returnedStartSlot.set(null);
      this.requestAutoScroll();
      this.notifyChange();
      return displaced;
    }
    const prior = this._pendingQueue?.text ?? null;
    this._pendingQueue = { text, queued_at: Date.now() };
    this.requestAutoScroll();
    this.notifyChange();
    const sessionId = this._sessionStats()?.session_id;
    if (!sessionId) {
      this._queueAwaitingSession = true;
      return prior;
    }
    try {
      const displaced = await queueMessage<{ text: string; queued_at: number } | null>(
        this.deps.tauri,
        { sessionId, text }
      );
      return displaced?.text ?? prior;
    } catch (err) {
      this.deps.log.warn(`[chat-state] queueMessage: backend invoke failed: ${String(err)}`);
      return prior;
    }
  }

  private async flushDeferredQueue(sessionId: string): Promise<void> {
    if (!this._queueAwaitingSession) return;
    this._queueAwaitingSession = false;
    const queued = this._pendingQueue;
    if (!queued) return;
    try {
      await queueMessage(this.deps.tauri, { sessionId, text: queued.text });
    } catch (err) {
      this.deps.log.warn(`[chat-state] flushDeferredQueue: backend invoke failed: ${String(err)}`);
    }
  }

  /** Cancel the queued message for the active session; no-op when empty. */
  async cancelQueuedMessage(): Promise<void> {
    if (!this._pendingQueue && this._startSlot) {
      this.clearStartSlot();
      return;
    }
    this._queueAwaitingSession = false;
    const sessionId = this._sessionStats()?.session_id;
    if (!sessionId) {
      this._pendingQueue = null;
      this.notifyChange();
      return;
    }
    try {
      await cancelQueuedMessage(this.deps.tauri, { sessionId });
    } catch (err) {
      this.deps.log.warn(`[chat-state] cancelQueuedMessage: backend invoke failed: ${String(err)}`);
    }
    this._pendingQueue = null;
    this.notifyChange();
  }

  /** Drops the start slot. */
  settleReturnedStartSlot(): void {
    this.clearStartSlot();
  }

  /**
   * Copies the message at `index` to the clipboard; elides tool/thinking/ask_user blocks.
   * @param index - Index into `messages` of the entry to copy.
   * @returns `true` on success, `false` on out-of-range / empty / write failure.
   */
  copyMessage(index: number): boolean {
    const msg = this._messages[index];
    if (!msg) return false;
    const text = blocksToPlainText(msg.blocks);
    if (!text) return false;
    const ok = this.deps.clipboard.copy(text);
    if (!ok) {
      this.deps.log.warn('[chat-state] copyMessage: clipboard write failed');
    }
    return ok;
  }

  /** Returns whether the last assistant turn can be retried (ADR-046). */
  canRetryLastAssistant(): boolean {
    return this.findRetryAnchor() !== null;
  }

  private findRetryAnchor(): {
    sessionId: string;
    userUuid: string;
    lastAssistantIdx: number;
    userIdx: number;
  } | null {
    if (this.isStreaming) return null;
    const sessionId = this._sessionStats()?.session_id;
    if (!sessionId) return null;
    const anchor = findRetryAnchorIn(this._messages, 'Committed');
    return anchor === null ? null : { sessionId, ...anchor };
  }

  /** Retries the last assistant turn via the backend `retry_last_turn` command (ADR-046). */
  async retryLastAssistant(): Promise<void> {
    const anchor = this.findRetryAnchor();
    if (!anchor) return;
    const { sessionId, userUuid, lastAssistantIdx, userIdx } = anchor;

    const trimmed = this._messages.slice(0, lastAssistantIdx);
    trimmed[userIdx] = { ...trimmed[userIdx], edited_at: Date.now() };
    const before = this._messages;
    this._messages = trimmed;
    this._currentBlocks = [];
    this.isStreaming = true;
    this._turnId += 1;
    this._deferredEffort.set(null);
    this.requestAutoScroll();
    this.notifyChange();

    try {
      await retryLastTurn(this.deps.tauri, {
        sessionId,
        userUuid,
        tabId: this.tabId,
        model: await this.resolveLaunchModel(),
      });
    } catch (err) {
      this.deps.log.error(`[chat-state] retryLastAssistant: invoke failed: ${String(err)}`);
      this._messages = [
        ...before,
        {
          role: 'assistant',
          blocks: [{ type: 'error', content: `Retry failed: ${err}` }],
          timestamp: Date.now(),
        },
      ];
      this._currentBlocks = [];
      this.isStreaming = false;
      this.notifyChange();
    }
  }

  /** A container restart began: forgets the routed launch marker and interrupts a streaming turn. */
  async interruptForRestart(): Promise<void> {
    this._launchedFor = null;
    const streaming = this.isStreaming;
    await this.interruptTurn();
    this._interruptedForRestart = streaming;
  }

  /** A container restart failed: applies the picks that queued behind it. */
  releasePicksAfterFailedRestart(): void {
    this.releasePendingPicks();
  }

  /** Resumes the session a restart interrupted when the container was not recreated. */
  async resumeAfterAbandonedRestart(): Promise<void> {
    if (this._interruptedForRestart) await this.decideResumeAfterRestart();
  }

  /** Resumes the durable session after a container restart, asking the decider when history may not fit. */
  async decideResumeAfterRestart(): Promise<void> {
    this._interruptedForRestart = false;
    const id = this._lastKnownSessionId;
    if (!id) return;
    this.restartResumesSignal.update((n) => n + 1);
    try {
      await this.resumeAfterRestart(id);
    } finally {
      this.restartResumesSignal.update((n) => n - 1);
    }
  }

  private async resumeAfterRestart(id: string): Promise<void> {
    await this.refreshLlmConfigCache();
    if (this._lastKnownSessionId !== id) return;
    const historyTokens = this._lastContextTokens;
    const windowTokens = this._persistedContextTokens;
    const fits = historyFitsTarget(historyTokens, windowTokens);
    this.deps.log.info(
      `[chat-state] restart resume decision: history_tokens=${historyTokens ?? 'unknown'} window_tokens=${windowTokens ?? 'unknown'} fits=${fits} decider=${this._resumeDecider !== null}`
    );
    if (fits) {
      await this.resumeConversation(id);
      return;
    }
    if (this._resumeDecider) {
      const choice = await this._resumeDecider();
      if (this._lastKnownSessionId !== id) return;
      if (choice === 'resume') await this.resumeConversation(id);
      else await this.startFreshSession();
    } else {
      await this.resumeConversation(id);
    }
  }

  private async startFreshSession(): Promise<void> {
    try {
      await this.replaceConversation();
    } catch (err) {
      const content = `Could not start a new conversation: ${err instanceof Error ? err.message : String(err)}`;
      this.deps.log.error(`[chat-state] startFreshSession failed: ${String(err)}`);
      this._messages = [
        ...this._messages,
        { role: 'assistant', blocks: [{ type: 'error', content }], timestamp: Date.now() },
      ];
      this.notifyChange();
    }
  }

  /**
   * Service-level (not component-level) so it works whether or not a ChatComponent is mounted.
   * @param sessionId - session UUID to resume.
   * @returns whether the session was resumed and ready.
   */
  async resumeConversation(sessionId: string): Promise<boolean> {
    if (this._disposed || this._resumeInProgress) return false;
    this._resumeInProgress = true;
    const project = this.project;
    if (this.deps.projectState.restartInFlightOf(this.project)) await this.outlastRestart();
    if (this.isStreaming) {
      await this.interruptTurn();
      if (this.deps.projectState.restartInFlightOf(this.project)) await this.outlastRestart();
    }
    const prior = this.captureConversationView();
    const wasEnded = this._sessionEnded();
    const droppedPick = this.detachPendingModelPick();
    this.resetForNewConversation();
    this.beginTranscriptLoad();
    const endStartingSession = this.beginStartingSession();
    const gen = this._sessionGeneration;
    this._optimisticSessionId = sessionId;
    this._lastKnownSessionId = sessionId;

    let outcome: StartOutcome = 'started';
    let sessionKept = false;
    try {
      if (!project) {
        this.returnStartSlot();
        return false;
      }

      if (this._modelWork.size > 0) await this.modelPicksSettled();
      await this.launchOnTabPair(project, gen, (pair) =>
        resumeConversation(this.deps.tauri, { project, sessionId, tabId: this.tabId, ...pair })
      );
      if (gen !== this._sessionGeneration) return false;
      const transcript = await getConversation<ConversationTranscript>(this.deps.tauri, {
        project,
        sessionId,
      }).catch((err) => {
        this.deps.log.error(`[chat-state] get_conversation failed: ${String(err)}`);
        return null;
      });
      if (gen !== this._sessionGeneration) return false;
      if (transcript) {
        this.loadMessages(toChatMessages(transcript));
        this._subagentRuns.update(
          (live) => new Map([...agentRunsFromTranscript(transcript), ...live])
        );
      } else {
        this.loadMessages([
          {
            role: 'assistant',
            blocks: [
              {
                type: 'error' as const,
                content:
                  'Could not load this conversation’s history. The session was resumed — new messages will work, but earlier ones are not shown.',
              },
            ],
            timestamp: Date.now(),
          },
        ]);
      }
      this.seedSessionId(sessionId);
      this.seedContextFromTranscript();
      void this.refreshChatPair();
    } catch (err) {
      this._optimisticSessionId = null;
      if (gen !== this._sessionGeneration || this._disposed) {
        this.deps.log.debug(
          `[chat-state] resumeConversation superseded by a reset: ${String(err)}`
        );
        return false;
      }
      this.deps.log.error(`[chat-state] resumeConversation failed: ${String(err)}`);
      const msg = String(err);
      sessionKept = msg.includes(SESSION_KEPT_MARKER);
      if (sessionKept) this.returnToKeptSession(prior, droppedPick);
      if (isNotAuthenticatedError(msg)) {
        outcome = 'auth';
        await this.deps.projectState.retryAuth(this.project);
      } else {
        outcome = 'failed';
        if (wasEnded && !sessionKept) this._sessionEnded.set(true);
        this.reportError(`Failed to resume session: ${withoutSessionKeptMarker(msg)}`);
      }
    } finally {
      this.endTranscriptLoad();
      endStartingSession();
      this._resumeInProgress = false;
      if (gen !== this._sessionGeneration) {
        this._optimisticSessionId = null;
        void this.startChatSession();
      }
    }
    if (gen !== this._sessionGeneration || this._disposed) return false;
    if (outcome === 'started') {
      if (this._turnCutOffSession() === sessionId) this.markTurnCutOff();
      this.releaseForReadySession();
      return true;
    }
    if (!sessionKept) this.dropPendingPicks();
    this.returnStartSlot();
    return false;
  }

  private async outlastRestart(): Promise<void> {
    let restart = this.deps.projectState.restartInFlightOf(this.project);
    while (restart) {
      await restart;
      restart = this.deps.projectState.restartInFlightOf(this.project);
    }
  }

  private releaseForReadySession(): void {
    const generation = this._sessionGeneration;
    void this.takePendingPicks().finally(() => {
      if (generation === this._sessionGeneration) this.takeStartSlot();
    });
  }

  private takeStartSlot(): void {
    const slot = this._startSlot;
    if (!slot || this._returnedStartSlot() !== null || this.sessionStartInFlightFromState()) return;
    this.clearStartSlot();
    if (this.isStreaming) void this.queueMessage(slot.text);
    else void this.sendMessage(slot.text);
  }

  private returnStartSlot(): void {
    if (this._startSlot) this._returnedStartSlot.set(this._startSlot.text);
  }

  private clearStartSlot(): void {
    this._startSlot = null;
    this._returnedStartSlot.set(null);
    this.notifyChange();
  }

  private static readonly DEFERRED_RECONCILE_BACKOFF_MS = [
    1000, 2000, 4000, 8000, 15000, 30000, 30000, 30000, 60000,
  ];

  private async reconcileFooterCost(assistantUuid: string | undefined, attempt = 0): Promise<void> {
    if (!assistantUuid) return;
    const project = this.project;
    if (!project) return;
    const capturedTurn = this._turnId;
    try {
      const u = await getUsageForResponse<ResponseUsage | null>(this.deps.tauri, {
        project,
        responseId: assistantUuid,
      });
      if (!u) return;
      if (isTerminalCostSource(u.cost_source)) {
        this.overwriteEntryCost(assistantUuid, u.cost_usd);
        const cur = this._sessionStats();
        if (cur) {
          const responseIds = this.conversationResponseIds(assistantUuid);
          const conversationCost = await getConversationCost<number | null>(this.deps.tauri, {
            project,
            responseIds,
          });
          this._sessionStats.set({ ...cur, total_cost: conversationCost });
        }
        this.notifyChange();
      }
      const backoff = ChatSessionStore.DEFERRED_RECONCILE_BACKOFF_MS;
      if (u.cost_source === 'deferred' && attempt < backoff.length) {
        setTimeout(() => {
          if (capturedTurn === this._turnId) {
            void this.reconcileFooterCost(assistantUuid, attempt + 1);
          }
        }, backoff[attempt]);
      }
    } catch (err) {
      this.deps.log.debug(`[chat-state] reconcileFooterCost best-effort failed: ${String(err)}`);
    }
  }

  private conversationResponseIds(latestUuid: string): string[] {
    const ids = new Set<string>();
    for (const m of this._messages) {
      if (m.role !== 'assistant') continue;
      for (const id of m.meta?.response_ids ?? (m.uuid ? [m.uuid] : [])) ids.add(id);
    }
    ids.add(latestUuid);
    return [...ids];
  }

  private overwriteEntryCost(uuid: string, cost: number | null): void {
    const idx = this._messages.findIndex((m) => m.uuid === uuid && m.meta);
    if (idx < 0) return;
    const m = this._messages[idx];
    const nextCost = typeof cost === 'number' && Number.isFinite(cost) ? cost : undefined;
    this._messages = [
      ...this._messages.slice(0, idx),
      { ...m, meta: { ...m.meta, cost: nextCost } },
      ...this._messages.slice(idx + 1),
    ];
  }

  private seedContextFromTranscript(): void {
    const usage = findLastNonZeroAssistantUsage(this._messages);
    if (!usage) return;
    this._lastContextTokens = contextTokensFrom(usage);
    const cur = this._sessionStats();
    if (cur) {
      this._sessionStats.set({ ...cur, context_usage: usage });
      this.notifyChange();
    }
  }

  private resolveContextWindow(liveValue: number | undefined): number | null {
    if (this.usesAnthropic()) {
      return this._contextSnapshot?.max_tokens ?? liveValue ?? this._contextWindowSize;
    }
    if (liveValue) return liveValue;
    if (this._persistedContextTokens) return this._persistedContextTokens;
    if (this._contextWindowSize) return this._contextWindowSize;
    if (this._currentProvider === null || isLocalProvider(this._currentProvider)) return null;
    return DEFAULT_CONTEXT_TOKENS;
  }

  /**
   * Shows an error in this tab.
   * @param content - The error text.
   */
  reportError(content: string): void {
    this.loadMessages([
      ...this.messagesFromState(),
      {
        role: 'assistant',
        blocks: [{ type: 'error' as const, content }],
        timestamp: Date.now(),
      },
    ]);
  }

  /** Re-reads `get_llm_config()` and updates the chat fallback-chain cache. */
  async refreshLlmConfigCache(): Promise<void> {
    try {
      const config = await getLlmConfig<LlmConfigResponse>(this.deps.tauri, {
        project: this.project,
      });
      this._persistedContextTokens = config.context_tokens ?? null;
      this._currentProvider = config.provider;
      const kind = config.providers?.find((p) => p.id === config.active?.provider_id)?.kind ?? null;
      const project = this.project;
      if (project && this._activeKind === 'anthropic_oauth' && kind !== 'anthropic_oauth') {
        this.deps.planUsage.drop(project);
      }
      this._activeKind = kind;
      if (this._persistedContextTokens && !this._sessionStats()?.usage) {
        this._contextWindowSize = this._persistedContextTokens;
      }
      this.notifyChange();
    } catch (err) {
      this.deps.log.debug(`[chat-state] refreshLlmConfigCache failed: ${String(err)}`);
    }
  }

  /**
   * Shows a `chat_model_switch_failed` refusal addressed to this tab.
   * @param model - The wire id the session was not switched to.
   * @param reason - Claude Code's own error text.
   */
  reportModelSwitchFailed(model: string, reason: string): void {
    this.deps.log.warn(`[chat-state] the session was not switched to ${model}: ${reason}`);
    this._modelSelectionError.set(modelSwitchRefused(this.deps.harness.name(), reason));
  }

  /**
   * Marks the store disposed (tab close, project switch): queued picks are dropped and in-flight
   * flows finish without side effects that escape this store.
   */
  dispose(): void {
    this._disposed = true;
    this._launchedFor = null;
    this.dropPendingPicks();
    this.setResumeDecider(null);
    this.deps.slash.clearSession(this.tabId);
    this.composerAttachments.dispose();
  }
}

/**
 * Why the project cannot take a new chat session ('' when it can).
 * @param projectState - The project lifecycle state.
 * @param project - The project the new session would start in.
 */
export function projectBlockedReason(
  projectState: ProjectStateService,
  project: string | null
): string {
  if (!project) return NEW_CONVERSATION_NO_PROJECT;
  return projectState.statusOf(project) === 'ready' ? '' : NEW_CONVERSATION_BUSY;
}

function appendOrCreateTextBlock(blocks: MessageBlock[], content: string): MessageBlock[] {
  const last = blocks[blocks.length - 1];
  if (last && last.type === 'text') {
    return [...blocks.slice(0, -1), { type: 'text', content: last.content + content }];
  }
  return [...blocks, { type: 'text', content }];
}

function appendOrCreateThinkingBlock(blocks: MessageBlock[], content: string): MessageBlock[] {
  if (!content) return blocks;
  const last = blocks[blocks.length - 1];
  if (last && last.type === 'thinking') {
    return [
      ...blocks.slice(0, -1),
      { type: 'thinking', content: last.content + content, collapsed: last.collapsed },
    ];
  }
  return [...blocks, { type: 'thinking', content, collapsed: true }];
}

function updateToolBlock(
  blocks: MessageBlock[],
  toolId: string,
  update: (tool: ToolUseBlock) => ToolUseBlock
): MessageBlock[] {
  return blocks.map((b) =>
    b.type === 'tool_use' && b.tool.tool_id === toolId ? { ...b, tool: update(b.tool) } : b
  );
}

function updateToolInput(blocks: MessageBlock[], toolId: string, delta: string): MessageBlock[] {
  return updateToolBlock(blocks, toolId, (t) => ({
    ...t,
    input: { kind: 'generic', raw_json: streamedInputJson(t.input) + delta },
  }));
}

function replaceToolInput(
  blocks: MessageBlock[],
  toolId: string,
  input: NormalizedToolInput
): MessageBlock[] {
  return updateToolBlock(blocks, toolId, (t) => ({ ...t, input }));
}

function interruptRunningTools(blocks: MessageBlock[]): MessageBlock[] {
  return blocks.map((b) => {
    if (b.type !== 'tool_use' || b.tool.status !== 'running') return b;
    const tool: ToolUseBlock = {
      type: 'tool_use',
      tool_id: b.tool.tool_id,
      tool_name: b.tool.tool_name,
      tool_kind: b.tool.tool_kind,
      input: b.tool.input,
      status: 'error',
      result: 'Interrupted',
      result_is_error: true,
    };
    return { ...b, tool };
  });
}

function findToolBlock(blocks: readonly MessageBlock[], toolId: string): ToolUseBlock | undefined {
  for (const b of blocks) {
    if (b.type === 'tool_use' && b.tool.tool_id === toolId) return b.tool;
  }
  return undefined;
}

function jsonParseError(input: string): string | null {
  try {
    JSON.parse(input);
    return null;
  } catch (err) {
    return err instanceof Error ? err.name : 'UnknownError';
  }
}

function streamedInputJson(input: NormalizedToolInput): string {
  return input.kind === 'generic' ? input.raw_json : '';
}

function isNoArgumentTool(streamed: string, complete: NormalizedToolInput): boolean {
  if (streamed !== '') return false;
  return (
    complete.kind === 'task_list' || (complete.kind === 'generic' && complete.raw_json === '{}')
  );
}

function findRetryAnchorIn(
  entries: readonly {
    role: 'user' | 'assistant';
    uuid?: string | null;
    uuid_status?: string;
    blocks?: readonly { type?: string; kind?: string }[];
  }[],
  committedTag: string
): { userUuid: string; lastAssistantIdx: number; userIdx: number } | null {
  let lastAssistantIdx = -1;
  for (let i = entries.length - 1; i >= 0; i -= 1) {
    if (entries[i].role === 'assistant') {
      lastAssistantIdx = i;
      break;
    }
  }
  if (lastAssistantIdx < 0) return null;
  const assistantStatus = entries[lastAssistantIdx].uuid_status;
  if (assistantStatus !== undefined && assistantStatus !== committedTag) return null;
  for (let i = lastAssistantIdx - 1; i >= 0; i -= 1) {
    const m = entries[i];
    if (m.role !== 'user') continue;
    if (!m.uuid) return null;
    if (m.uuid_status !== undefined && m.uuid_status !== committedTag) return null;
    const firstBlock = m.blocks?.[0];
    if (firstBlock?.type === 'chip' || firstBlock?.kind === 'chip') return null;
    if (firstBlock?.type === 'turn_origin' || firstBlock?.kind === 'turn_origin') return null;
    return { userUuid: m.uuid, lastAssistantIdx, userIdx: i };
  }
  return null;
}

function buildEntryMeta(
  data: {
    turn_usage?: TurnUsage;
    turn_cost?: number;
    model?: string;
    response_ids?: string[];
  },
  resolvedModel: string | undefined,
  suppressCost = false
): EntryMeta | undefined {
  const { turn_usage, turn_cost } = data;
  const model = data.model ?? resolvedModel;
  const responseIds = data.response_ids?.length ? data.response_ids : undefined;
  if (!turn_usage && !model && turn_cost === undefined && !responseIds) {
    return undefined;
  }
  const meta: EntryMeta = {};
  if (model) meta.model = model;
  if (turn_usage) meta.usage = turn_usage;
  if (responseIds) meta.response_ids = responseIds;

  if (!suppressCost && turn_cost !== undefined && Number.isFinite(turn_cost)) {
    meta.cost = turn_cost;
  }
  return meta;
}

function completeToolBlock(
  blocks: MessageBlock[],
  data: { tool_id: string; content: string; is_error: boolean }
): MessageBlock[] {
  return updateToolBlock(blocks, data.tool_id, (t) => finishedTool(t, data.content, data.is_error));
}

function choicesNamed(
  harnesses: HarnessChoice[],
  pair: DefaultPair,
  model: string | null
): ModelChoice[] {
  const anyModel = model === null || model === DEFAULT_ALIAS;
  const models = harnesses.find((harness) => harness.slug === pair.harness)?.models ?? [];
  return models.filter(
    (choice) =>
      choice.configuration_id === pair.configuration_id &&
      (anyModel || choice.model === model || choice.model === canonicalModelId(model))
  );
}

function finishedTool(
  tool: Pick<ToolUseBlock, 'tool_id' | 'tool_name' | 'tool_kind' | 'input'>,
  result: string,
  isError: boolean
): ToolUseBlock {
  const base = {
    type: 'tool_use' as const,
    tool_id: tool.tool_id,
    tool_name: tool.tool_name,
    tool_kind: tool.tool_kind,
    input: tool.input,
  };
  return isError
    ? { ...base, status: 'error', result, result_is_error: true }
    : { ...base, status: 'done', result, result_is_error: false };
}

function findLastUserIndexMissingUuid(msgs: readonly ChatMessage[]): number {
  for (let i = msgs.length - 1; i >= 0; i -= 1) {
    const m = msgs[i];
    if (m.role === 'user' && !m.uuid) return i;
  }
  return -1;
}

function findLastNonZeroAssistantUsage(msgs: readonly ChatMessage[]): TurnUsage | undefined {
  for (let i = msgs.length - 1; i >= 0; i -= 1) {
    const usage = msgs[i].role === 'assistant' ? msgs[i].meta?.usage : undefined;
    if (usage && !isZeroUsage(usage)) return usage;
  }
  return undefined;
}

function isZeroUsage(u: TurnUsage): boolean {
  return (
    u.input_tokens === 0 &&
    u.output_tokens === 0 &&
    u.cache_read_tokens === 0 &&
    u.cache_write_tokens === 0
  );
}

/** Snapshot of the legacy `ChatStateService` fields needed for projection. */
export interface LegacyStateSnapshot {
  messages: readonly ChatMessage[];
  currentBlocks: readonly MessageBlock[];
  isStreaming: boolean;
  pendingQueue: QueuedMessage | null;
  sessionStats: SessionStats | null;
  model: string;
}

/**
 * Project legacy ChatStateService fields onto a `ConversationStateTree` (ADR-042).
 * @param src - Snapshot of legacy backing fields.
 */
export function buildStateTreeFromLegacy(src: LegacyStateSnapshot): ConversationStateTree {
  const entries: ConversationEntryState[] = [];
  let nextIdx = 0;
  for (const m of src.messages) {
    entries.push({
      index: nextIdx,
      role: m.role,
      uuid: m.uuid ?? null,
      uuid_status: m.uuid_status === 'Committed' ? 'committed' : 'pending',
      blocks: messageBlocksToState(m.blocks),
      meta: m.meta
        ? {
            model: m.meta.model,
            usage: m.meta.usage,
            cost: m.meta.cost,
            response_ids: m.meta.response_ids,
          }
        : null,
      edited_at: m.edited_at ?? null,
      timestamp: m.timestamp,
    });
    nextIdx += 1;
  }
  if (src.currentBlocks.length > 0) {
    entries.push({
      index: nextIdx,
      role: 'assistant',
      uuid: null,
      uuid_status: 'pending',
      blocks: messageBlocksToState(src.currentBlocks),
      meta: null,
      edited_at: null,
      timestamp: 0,
    });
  }
  const totals: ConversationStateTree['session_totals'] = {
    input_tokens: src.sessionStats?.usage?.input_tokens ?? 0,
    output_tokens: src.sessionStats?.usage?.output_tokens ?? 0,
    cache_read_tokens: src.sessionStats?.usage?.cache_read_tokens ?? 0,
    cache_write_tokens: src.sessionStats?.usage?.cache_write_tokens ?? 0,
    cost: src.sessionStats?.total_cost ?? 0,
    turn_count: src.messages.filter((m) => m.role === 'assistant').length,
  };
  return {
    session_id: src.sessionStats?.session_id || null,
    entries,
    session_totals: totals,
    pending_queue: src.pendingQueue,
    model: src.sessionStats?.model ?? src.model ?? null,
    is_streaming: src.isStreaming,
  };
}

/**
 * Project committed `state().entries` onto the legacy `ChatMessage[]` shape; the trailing
 * live-streaming entry is dropped (it lives under `currentBlocksFromState`).
 * @param entries - State-tree entries to convert.
 */
export function stateEntriesToChatMessages(
  entries: readonly ConversationEntryState[]
): readonly ChatMessage[] {
  const out: ChatMessage[] = [];
  for (let i = 0; i < entries.length; i += 1) {
    const e = entries[i];
    const isLastLive =
      i === entries.length - 1 &&
      e.role === 'assistant' &&
      e.uuid_status !== 'committed' &&
      e.meta === null &&
      e.timestamp === 0;

    if (isLastLive) continue;
    out.push({
      role: e.role,
      blocks: stateBlocksToMessageBlocks(e.blocks),
      timestamp: e.timestamp,
      uuid: e.uuid ?? undefined,
      uuid_status: e.uuid_status === 'committed' ? 'Committed' : 'Pending',
      meta: e.meta ?? undefined,
      edited_at: e.edited_at ?? undefined,
    });
  }
  return out;
}

/**
 * Convert state-tree blocks back to the legacy MessageBlock union.
 * @param blocks - State-tree blocks to convert.
 */
export function stateBlocksToMessageBlocks(blocks: readonly MessageBlockState[]): MessageBlock[] {
  const out: MessageBlock[] = [];
  for (const b of blocks) {
    switch (b.kind) {
      case 'text':
        out.push({ type: 'text', content: b.content });
        break;
      case 'thinking':
        out.push({ type: 'thinking', content: b.content, collapsed: true });
        break;
      case 'tool_use': {
        const baseTool = {
          type: 'tool_use' as const,
          tool_id: b.tool_id,
          tool_name: b.tool_name,
          tool_kind: b.tool_kind,
          input: b.input,
        };
        const tool: ToolUseBlock =
          b.result === null
            ? { ...baseTool, status: 'running' }
            : finishedTool(baseTool, b.result, b.is_error);
        out.push({ type: 'tool_use', tool });
        break;
      }
      case 'ask_user':
        out.push({
          type: 'ask_user',
          question: {
            tool_id: b.tool_id,
            questions: b.questions.map(cloneQuestionItem),
            current_index: b.current_index,
            answers: [...b.answers],
          },
        });
        break;
      case 'error': {
        const errorKind = watchdogErrorKind(b.content) ?? authErrorBlockKind(b.content);
        out.push({
          type: 'error',
          content: b.content,
          ...(errorKind !== undefined ? { kind: errorKind } : {}),
        });
        break;
      }
      case 'image':
        out.push({ type: 'image', media_type: b.media_type, alt: b.alt ?? undefined });
        break;
      case 'file':
        out.push({ type: 'file', filename: b.filename, size_bytes: b.size_bytes });
        break;
      case 'chip':
        out.push({ type: 'chip', command: b.command, argument: b.argument });
        break;
      case 'turn_origin':
        out.push({ type: 'turn_origin', origin: b.origin });
        break;
      default: {
        const unknownKind = (b as { kind: string }).kind;
        pluginLogWarn(
          `[chat-state] stateBlocksToMessageBlocks: dropping unknown block kind "${unknownKind}"`
        ).catch(() => {});
        out.push({ type: 'error', content: `Unsupported message block: ${unknownKind}` });
        break;
      }
    }
  }
  return out;
}

function authErrorBlockKind(content: string): ErrorBlockKind | undefined {
  return content === SESSION_EXPIRED_MESSAGE || content === CREDENTIALS_REJECTED_MESSAGE
    ? 'auth_required'
    : undefined;
}

function cloneQuestionItem(q: AskUserQuestionItem): AskUserQuestionItem {
  return {
    question: q.question,
    header: q.header,
    multi_select: q.multi_select,
    options: q.options.map((o) => ({ label: o.label, value: o.value })),
  };
}

/**
 * Converts SDK message blocks into the serializable shape persisted to the chat state store
 * (drops live-only fields and normalizes tool payloads).
 * @param blocks - Live message blocks emitted by the agent SDK for one turn.
 */
export function messageBlocksToState(blocks: readonly MessageBlock[]): MessageBlockState[] {
  const out: MessageBlockState[] = [];
  for (const b of blocks) {
    switch (b.type) {
      case 'text':
        out.push({ kind: 'text', content: b.content });
        break;
      case 'thinking':
        out.push({ kind: 'thinking', content: b.content });
        break;
      case 'tool_use': {
        const t = b.tool;
        out.push({
          kind: 'tool_use',
          tool_id: t.tool_id,
          tool_name: t.tool_name,
          tool_kind: t.tool_kind,
          input: t.input,
          result: t.status === 'done' || t.status === 'error' ? t.result : null,
          is_error: t.status === 'error',
        });
        break;
      }
      case 'ask_user':
        out.push({
          kind: 'ask_user',
          tool_id: b.question.tool_id,
          questions: b.question.questions.map(cloneQuestionItem),
          current_index: b.question.current_index,
          answers: [...b.question.answers],
        });
        break;
      case 'error':
        out.push({ kind: 'error', content: b.content });
        break;
      case 'image':
        out.push({ kind: 'image', media_type: b.media_type, alt: b.alt ?? null });
        break;
      case 'file':
        out.push({ kind: 'file', filename: b.filename, size_bytes: b.size_bytes });
        break;
      case 'permission_prompt':
        break;
      case 'chip':
        out.push({ kind: 'chip', command: b.command, argument: b.argument });
        break;
      case 'turn_origin':
        out.push({ kind: 'turn_origin', origin: b.origin });
        break;
    }
  }
  return out;
}

/**
 * Flatten blocks into plain text; elides tool inputs/outputs, thinking, and ask_user.
 * @param blocks - The message blocks to flatten.
 */
export function blocksToPlainText(blocks: readonly MessageBlock[]): string {
  const parts: string[] = [];
  for (const b of blocks) {
    if (b.type === 'text') parts.push(b.content);
    else if (b.type === 'error') parts.push(b.content);
  }
  return parts.join('\n\n').trim();
}

/**
 * Only a known window at or below a known history size counts as not fitting; unknown values resume.
 * @param historyTokens - Tokens used by the conversation so far, or null if unknown.
 * @param windowTokens - Target model's context window, or null if undiscovered.
 */
export function historyFitsTarget(
  historyTokens: number | null,
  windowTokens: number | null
): boolean {
  if (historyTokens == null || windowTokens == null) return true;
  return historyTokens < windowTokens;
}

/**
 * Maps a backend `ConversationTranscript` into the live-chat `ChatMessage[]` shape.
 * @param transcript - Backend conversation transcript to convert.
 */
export function toChatMessages(transcript: ConversationTranscript): ChatMessage[] {
  return transcript.messages.map((msg) => {
    const role: 'user' | 'assistant' = msg.role === 'user' ? 'user' : 'assistant';
    const blocks: MessageBlock[] =
      msg.blocks && msg.blocks.length > 0
        ? msg.blocks.map(historyBlockToMessageBlock)
        : [{ type: 'text', content: msg.content }];
    const timestamp = msg.timestamp ? new Date(msg.timestamp).getTime() : Date.now();
    const base: ChatMessage = { role, blocks, timestamp };
    if (msg.uuid) {
      base.uuid = msg.uuid;
      base.uuid_status = 'Committed';
    }
    if (msg.model !== undefined || msg.usage !== undefined || msg.response_ids?.length) {
      base.meta = {};
      if (msg.model !== undefined) base.meta.model = msg.model;
      if (msg.usage !== undefined) base.meta.usage = msg.usage;
      if (msg.response_ids?.length) base.meta.response_ids = msg.response_ids;
    }
    return base;
  });
}

function historyBlockToMessageBlock(block: HistoryMessageBlock): MessageBlock {
  let converted: MessageBlock;
  switch (block.type) {
    case 'text':
      converted = { type: 'text', content: block.content };
      break;
    case 'thinking':
      converted = { type: 'thinking', content: block.content, collapsed: true };
      break;
    case 'error':
      converted = { type: 'error', content: block.content };
      break;
    case 'control_chip':
      converted = { type: 'chip', command: block.command, argument: block.argument };
      break;
    case 'turn_origin':
      converted = { type: 'turn_origin', origin: block.origin };
      break;
    case 'tool_use':
      converted = {
        type: 'tool_use',
        tool: finishedTool(
          {
            tool_id: block.tool_id,
            tool_name: block.tool_name,
            tool_kind: block.tool_kind,
            input: block.input,
          },
          block.result ?? '',
          block.is_error
        ),
      };
      break;
  }
  return converted;
}
