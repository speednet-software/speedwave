import { computed, signal, type Signal } from '@angular/core';
import type {
  ChatPair,
  ChatSelection,
  ConfigurationKind,
  ConfigurationView,
  LeftPair,
  ShownPair,
  StartedOn,
  TabPairAnswer,
} from '../models/llm-configuration';

interface PickedModel {
  readonly pair: ChatSelection;
  readonly wireId: string;
  readonly kind: ConfigurationKind;
}

/** A model a person picked for the conversation of a tab, with its place among the choices. */
export interface ModelPick extends PickedModel {
  readonly order: number;
  readonly chat: number;
}

interface Choice {
  readonly order: number;
  readonly chat: number;
  readonly pair: ChatSelection;
  readonly ran: boolean;
  readonly before: Choice | null;
}

interface Chat {
  readonly id: number;
  readonly sessionId: string | null;
  readonly pair: ChatSelection | null;
  readonly onlyHere: boolean;
  readonly followsDefault: boolean;
}

/** What a tab knows about its pair at one moment. */
export interface PairSnapshot {
  readonly order: number;
  readonly chat: Chat;
  readonly choice: Choice | null;
  readonly waiting: ModelPick | null;
}

interface NextNewChat {
  readonly pair: ChatSelection;
  readonly savedModel: string | null;
}

interface PairRead {
  readonly order: number;
  readonly revision: number;
}

/** The harness, the model and the configuration one chat tab shows and starts on. */
export class TabPair {
  private readonly chat = signal<Chat>(newChat(0));
  private readonly choice = signal<Choice | null>(null);
  private readonly waiting = signal<ModelPick | null>(null);
  private readonly next = signal<NextNewChat | null>(null);
  private readonly configurations = signal<ReadonlyMap<string, ConfigurationView | null>>(
    new Map()
  );
  private lastSent = 0;
  private lastChoice = 0;
  private lastChat = 0;
  private lastRead = 0;
  private lastAnswered = 0;
  private revision = 0;
  private startInFlight = false;

  readonly shown: Signal<ShownPair | null> = computed(() =>
    this.described(this.waiting()?.pair ?? this.settled())
  );

  readonly kind: Signal<ConfigurationKind | null> = computed(
    () => this.described(this.settled())?.configuration?.kind ?? null
  );

  readonly window: Signal<number | null> = computed(() => {
    const pair = this.described(this.settled());
    const configuration = pair?.configuration;
    const stored = configuration?.model === pair?.model ? configuration?.context_tokens : null;
    return pair?.context_tokens ?? stored ?? null;
  });

  readonly undescribed: Signal<boolean> = computed(() => {
    const pair = this.waiting()?.pair ?? this.settled();
    return pair !== null && !this.configurations().has(pair.configuration_id);
  });

  readonly ofCard: Signal<ChatSelection | null> = computed(() => {
    const { sessionId, pair } = this.chat();
    const choice = this.ownChoice();
    return sessionId === null || (choice && !choice.ran) ? (choice?.pair ?? null) : pair;
  });

  private readonly settled = computed<ChatSelection | null>(() => {
    const { pair, followsDefault } = this.chat();
    const choice = this.ownChoice();
    const unrun = choice && !choice.ran ? choice.pair : null;
    return unrun ?? pair ?? choice?.pair ?? (followsDefault ? (this.next()?.pair ?? null) : null);
  });

  private readonly ownChoice = computed(() => {
    const { id, sessionId } = this.chat();
    const choice = this.choice();
    return sessionId === null || choice?.chat === id ? choice : null;
  });

  /**
   * Takes over the pair of a saved card.
   * @param sessionId - Session of the card.
   * @param pair - Pair of the card.
   */
  restored(sessionId: string | null, pair: ChatSelection | null): void {
    if (sessionId !== null) {
      this.continues(sessionId);
      this.chat.update((chat) => ({ ...chat, pair, onlyHere: pair !== null }));
    } else if (pair !== null) {
      this.choose(pair);
    }
  }

  /**
   * Chooses the pair of the new chat that begins next.
   * @param pair - The pair.
   */
  choose(pair: ChatSelection): void {
    const before = lastRun(this.choice());
    this.waiting.set(null);
    this.newChat();
    this.choice.set({
      order: ++this.lastChoice,
      chat: this.chat().id,
      pair,
      ran: false,
      before,
    });
  }

  /**
   * Picks another model of the configuration the conversation runs on.
   * @param model - The picked model.
   * @returns The pick, which waits until it is sent or kept.
   */
  pick(model: PickedModel): ModelPick {
    const pick = { ...model, order: ++this.lastChoice, chat: this.chat().id };
    this.waiting.set(pick);
    return pick;
  }

  /**
   * Whether the person chose nothing after a pick.
   * @param pick - The pick.
   */
  isNewest(pick: ModelPick): boolean {
    return pick.order === this.lastChoice;
  }

  /** The pick that waits to be sent. */
  waitingPick(): ModelPick | null {
    const waiting = this.waiting();
    return waiting !== null && waiting.order !== this.lastSent ? waiting : null;
  }

  /**
   * Records that a pick is on its way to the session.
   * @param pick - The pick.
   */
  sending(pick: ModelPick): void {
    this.lastSent = pick.order;
  }

  /**
   * Records that the session took a pick.
   * @param pick - The pick.
   */
  accepted(pick: ModelPick): void {
    this.revision += 1;
    if (this.chat().id === pick.chat) {
      this.chat.update((chat) => ({ ...chat, pair: pick.pair, onlyHere: false }));
    }
    this.settle(pick, true);
  }

  /**
   * Keeps a pick no session took for the next start.
   * @param pick - The pick.
   */
  keep(pick: ModelPick): void {
    this.settle(pick, false);
  }

  /**
   * Drops a pick the session refused.
   * @param pick - The pick.
   */
  refused(pick: ModelPick): void {
    if (this.waiting()?.order === pick.order) this.waiting.set(null);
  }

  /** Keeps the pick that waits to be sent, when there is one, for the next start. */
  keepWaiting(): void {
    const waiting = this.waitingPick();
    if (waiting) this.keep(waiting);
  }

  /** Begins a new chat in the tab. */
  newChat(): void {
    this.leaveChat(newChat(++this.lastChat));
  }

  /**
   * Goes on with a stored conversation.
   * @param sessionId - Its session.
   */
  continues(sessionId: string): void {
    const chat = this.chat();
    this.leaveChat(
      chat.sessionId === sessionId
        ? chat
        : { ...newChat(++this.lastChat), sessionId, followsDefault: false }
    );
  }

  /**
   * Records the session id the running process gave to the conversation.
   * @param sessionId - The session id.
   */
  identified(sessionId: string): void {
    this.chat.update((chat) => (chat.sessionId === sessionId ? chat : { ...chat, sessionId }));
  }

  /** The pair the next start asks for; none leaves the pair to the backend. */
  forStart(): ChatSelection | null {
    const { sessionId, pair, onlyHere } = this.chat();
    const choice = this.ownChoice();
    const asked = choice && (sessionId === null || !choice.ran) ? choice.pair : null;
    return asked ?? (onlyHere ? pair : null);
  }

  /** Records that a start is on its way. */
  starting(): void {
    this.startInFlight = true;
  }

  /**
   * Takes the pair a start runs on.
   * @param on - The answer of the start.
   */
  started(on: StartedOn): void {
    const own = this.ownChoice();
    const pair = selectionOf(on);
    const onDefault = own === null || on.left?.kind === 'on_default';
    this.revision += 1;
    this.startInFlight = false;
    this.learn(on);
    if (own) this.choice.set(choiceAfter(own, this.chat().id, on.left));
    if (onDefault && this.chat().sessionId === null) this.next.set({ pair, savedModel: null });
    this.chat.update((chat) => ({ ...chat, pair, onlyHere: false }));
  }

  /** Records that the start on its way failed. */
  startFailed(): void {
    this.startInFlight = false;
  }

  /** Records that the backend dropped the session, so the next start names the pair again. */
  sessionDropped(): void {
    this.chat.update((chat) => ({ ...chat, onlyHere: chat.pair !== null }));
  }

  /** Begins a read of what the backend knows. */
  beginRead(): PairRead {
    return { order: ++this.lastRead, revision: this.revision };
  }

  /**
   * Takes what the backend knows, unless the tab knows something newer.
   * @param read - The read.
   * @param answer - Its answer.
   */
  answered(read: PairRead, answer: TabPairAnswer | null): void {
    if (read.order < this.lastAnswered) return;
    this.lastAnswered = read.order;
    const current = read.revision === this.revision;
    if (answer) this.learn(answer);
    if (answer === null) {
      this.next.set(null);
    } else if (answer.state === 'next_new_chat') {
      this.next.set({ pair: selectionOf(answer), savedModel: answer.saved_model ?? null });
      if (current && !this.startInFlight) this.noSessionRuns();
    } else if (current && this.isOfThisChat(answer)) {
      this.chat.update((chat) => ({ ...chat, pair: selectionOf(answer), onlyHere: false }));
    }
  }

  /**
   * Takes the descriptions of the configurations of the project.
   * @param configurations - The configurations.
   */
  describe(configurations: readonly ConfigurationView[]): void {
    this.configurations.set(new Map(configurations.map((entry) => [entry.id, entry])));
  }

  /** What the tab knows now, to come back to. */
  snapshot(): PairSnapshot {
    return {
      order: this.lastChoice,
      chat: this.chat(),
      choice: this.choice(),
      waiting: this.waitingPick(),
    };
  }

  /**
   * Comes back to a conversation the backend kept, with what the person chose since.
   * @param kept - What the tab knew about it.
   */
  returnTo(kept: PairSnapshot): void {
    const choice = this.choice();
    this.revision += 1;
    this.startInFlight = false;
    this.chat.set(kept.chat);
    this.choice.set(choice && choice.order > kept.order ? choice : kept.choice);
    if (this.lastChoice === kept.order) this.waiting.set(kept.waiting);
  }

  private described(pair: ChatSelection | null): ShownPair | null {
    const next = this.next();
    return (
      pair && {
        harness: pair.harness,
        model: pair.model ?? null,
        configuration_id: pair.configuration_id,
        context_tokens: pair.context_tokens ?? null,
        configuration: this.configurations().get(pair.configuration_id) ?? null,
        saved_model: next?.pair === pair ? next.savedModel : null,
      }
    );
  }

  private settle(pick: ModelPick, ran: boolean): void {
    const choice = this.choice();
    if (this.waiting()?.order === pick.order) this.waiting.set(null);
    if (choice === null || choice.order < pick.order) {
      const before = ran ? null : lastRun(choice);
      this.choice.set({ order: pick.order, chat: pick.chat, pair: pick.pair, ran, before });
    }
  }

  private leaveChat(next: Chat): void {
    this.keepWaiting();
    this.revision += 1;
    this.startInFlight = false;
    this.chat.set(next);
  }

  private learn(pair: ChatPair): void {
    this.configurations.update((known) =>
      new Map(known).set(pair.configuration_id, pair.configuration ?? null)
    );
  }

  private noSessionRuns(): void {
    this.chat.update((chat) =>
      chat.sessionId === null || chat.pair === null
        ? { ...chat, pair: null, followsDefault: true }
        : chat
    );
  }

  private isOfThisChat(answer: Exclude<TabPairAnswer, { state: 'next_new_chat' }>): boolean {
    const { sessionId, onlyHere } = this.chat();
    const sameSession = answer.session_id === sessionId;
    return answer.state === 'ended'
      ? sameSession && !onlyHere
      : !this.startInFlight && (sameSession || sessionId === null || answer.session_id === null);
  }
}

function newChat(id: number): Chat {
  return { id, sessionId: null, pair: null, onlyHere: false, followsDefault: true };
}

function lastRun(choice: Choice | null): Choice | null {
  return choice === null || choice.ran ? choice : choice.before;
}

function choiceAfter(own: Choice, chat: number, left: LeftPair | null): Choice | null {
  let after: Choice | null = { ...own, chat, ran: true, before: null };
  if (left?.kind === 'kept_earlier') after = own.before;
  else if (left?.kind === 'on_default') after = null;
  return after;
}

function selectionOf(pair: ChatPair): ChatSelection {
  return {
    harness: pair.harness,
    model: pair.model,
    configuration_id: pair.configuration_id,
    context_tokens: pair.context_tokens,
  };
}
