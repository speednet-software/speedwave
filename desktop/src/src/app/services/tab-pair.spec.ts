import { describe, it, expect, beforeEach } from 'vitest';
import { makeChatPair } from '../testing/chat-pair';
import type {
  ChatPair,
  ChatSelection,
  LeftPair,
  StartedOn,
  TabPairAnswer,
} from '../models/llm-configuration';
import { TabPair } from './tab-pair';

const SUBSCRIPTION = makeChatPair('anthropic_oauth', { model: 'claude-opus-5' });
const OPENROUTER = makeChatPair('open_router', { model: 'vendor/x' });
const LOCAL = makeChatPair('local', { model: 'local/a', context_tokens: 8_192 });

function selection(pair: ChatPair, model: string | null = pair.model): ChatSelection {
  const { harness, configuration_id, context_tokens } = pair;
  return { harness, model, configuration_id, context_tokens };
}

function started(pair: ChatPair, left: LeftPair | null = null): StartedOn {
  return { ...pair, left };
}

function running(pair: ChatPair, sessionId: string | null): TabPairAnswer {
  return { ...pair, state: 'running', session_id: sessionId };
}

function nextNewChat(pair: ChatPair, savedModel: string | null = null): TabPairAnswer {
  return { ...pair, state: 'next_new_chat', saved_model: savedModel };
}

function model(pair: ChatPair, id: string): Parameters<TabPair['pick']>[0] {
  const kind = pair.configuration?.kind ?? 'local';
  return { pair: selection(pair, id), wireId: `${pair.configuration_id}/${id}`, kind };
}

describe('TabPair', () => {
  let tab: TabPair;

  beforeEach(() => {
    tab = new TabPair();
  });

  function answer(value: TabPairAnswer | null): void {
    tab.answered(tab.beginRead(), value);
  }

  function start(on: StartedOn): void {
    tab.starting();
    tab.started(on);
  }

  function conversationOn(pair: ChatPair, sessionId: string): void {
    start(started(pair));
    tab.identified(sessionId);
  }

  it('an empty tab follows the default pair of the moment and asks for no pair', () => {
    answer(nextNewChat({ ...SUBSCRIPTION, model: null }, 'claude-sonnet-5'));

    expect(tab.shown()).toMatchObject({
      configuration_id: 'anthropic_oauth',
      saved_model: 'claude-sonnet-5',
    });
    expect(tab.forStart()).toBeNull();

    answer(nextNewChat(LOCAL));

    expect(tab.shown()?.configuration_id).toBe('local');
    expect(tab.ofCard()).toBeNull();
  });

  it('an empty tab whose process died shows the default the next message starts on', () => {
    start(started(SUBSCRIPTION));

    answer(nextNewChat(LOCAL));

    expect(tab.shown()?.configuration_id).toBe('local');
  });

  it('a conversation keeps its pair when the tab has no session left and the default is another', () => {
    conversationOn(OPENROUTER, 'sess-1');

    answer(nextNewChat(SUBSCRIPTION));

    expect(tab.shown()?.configuration_id).toBe('open_router');
    expect(tab.ofCard()).toEqual(selection(OPENROUTER));
  });

  it('a pick shows at once and is asked for by the next start only when no session took it', () => {
    conversationOn(OPENROUTER, 'sess-1');

    const pick = tab.pick(model(OPENROUTER, 'vendor/y'));

    expect(tab.shown()?.model).toBe('vendor/y');
    expect(tab.ofCard()?.model).toBe('vendor/x');

    tab.keep(pick);

    expect(tab.forStart()?.model).toBe('vendor/y');
    expect(tab.ofCard()?.model).toBe('vendor/y');

    start(started({ ...OPENROUTER, model: 'vendor/y' }));

    expect(tab.forStart()).toBeNull();
    expect(tab.shown()?.model).toBe('vendor/y');
  });

  it('an accepted pick is the pair of the conversation and of the next new chat', () => {
    conversationOn(OPENROUTER, 'sess-1');
    const pick = tab.pick(model(OPENROUTER, 'vendor/y'));

    tab.sending(pick);
    tab.accepted(pick);

    expect(tab.ofCard()?.model).toBe('vendor/y');
    tab.newChat();
    expect(tab.forStart()?.model).toBe('vendor/y');
  });

  it('a refused pick shows the model the conversation runs', () => {
    conversationOn(OPENROUTER, 'sess-1');
    const pick = tab.pick(model(OPENROUTER, 'vendor/y'));

    tab.sending(pick);
    tab.refused(pick);

    expect(tab.shown()?.model).toBe('vendor/x');
    expect(tab.forStart()).toBeNull();
  });

  it('a model typed after a pick is shown instead of the pick', () => {
    conversationOn(OPENROUTER, 'sess-1');
    const pick = tab.pick(model(OPENROUTER, 'vendor/y'));
    tab.accepted(pick);

    answer(running({ ...OPENROUTER, model: 'vendor/typed' }, 'sess-1'));

    expect(tab.shown()?.model).toBe('vendor/typed');
    expect(tab.ofCard()?.model).toBe('vendor/typed');
  });

  describe('the later choice of the person wins', () => {
    it('a pair chosen after a waiting pick starts the new chat', () => {
      start(started(OPENROUTER));
      const waiting = tab.pick(model(OPENROUTER, 'vendor/y'));

      tab.choose(selection(LOCAL));
      tab.newChat();

      expect(tab.forStart()).toEqual(selection(LOCAL));
      expect(tab.isNewest(waiting)).toBe(false);
      expect(tab.waitingPick()).toBeNull();
    });

    it('the answer to an earlier pick does not come back over a pair chosen meanwhile', () => {
      conversationOn(OPENROUTER, 'sess-1');
      const sent = tab.pick(model(OPENROUTER, 'vendor/y'));
      tab.sending(sent);
      tab.choose(selection(LOCAL));
      tab.newChat();

      tab.accepted(sent);

      expect(tab.forStart()).toEqual(selection(LOCAL));
      expect(tab.shown()?.configuration_id).toBe('local');
    });

    it('a pick made while an earlier one is on its way stays the shown one', () => {
      conversationOn(OPENROUTER, 'sess-1');
      const first = tab.pick(model(OPENROUTER, 'vendor/y'));
      tab.sending(first);
      const second = tab.pick(model(OPENROUTER, 'vendor/z'));

      tab.accepted(first);

      expect(tab.shown()?.model).toBe('vendor/z');
      tab.refused(second);
      expect(tab.shown()?.model).toBe('vendor/y');
    });
  });

  it('a pick that waited is the pair of the new chat that begins before it was taken', () => {
    conversationOn(OPENROUTER, 'sess-1');
    tab.pick(model(OPENROUTER, 'vendor/y'));

    tab.newChat();

    expect(tab.waitingPick()).toBeNull();
    expect(tab.forStart()?.model).toBe('vendor/y');
  });

  it('a pick made in one conversation does not reach another one the tab goes on with', () => {
    conversationOn(OPENROUTER, 'sess-1');
    tab.keep(tab.pick(model(OPENROUTER, 'vendor/y')));

    tab.continues('sess-2');

    expect(tab.forStart()).toBeNull();
    expect(tab.shown()).toBeNull();

    answer({ ...LOCAL, state: 'ended', session_id: 'sess-2' });

    expect(tab.shown()?.configuration_id).toBe('local');
  });

  it('a pick made on a conversation goes with it when it is resumed', () => {
    conversationOn(OPENROUTER, 'sess-1');
    tab.keep(tab.pick(model(OPENROUTER, 'vendor/y')));

    tab.continues('sess-1');

    expect(tab.forStart()?.model).toBe('vendor/y');
  });

  it('a restored card names its pair to the next start of its conversation', () => {
    tab.restored('sess-1', selection(LOCAL));

    expect(tab.forStart()).toEqual(selection(LOCAL));
    expect(tab.ofCard()).toEqual(selection(LOCAL));

    start(started(LOCAL));
    expect(tab.forStart()).toBeNull();
    tab.newChat();
    expect(tab.forStart()).toBeNull();
  });

  it('a restored card without a conversation names its pair to its first chat', () => {
    tab.restored(null, selection(LOCAL));

    expect(tab.forStart()).toEqual(selection(LOCAL));
  });

  describe('a start that left the pair it was asked for', () => {
    it('goes back to the earlier pick of the tab', () => {
      tab.choose(selection(OPENROUTER));
      start(started(OPENROUTER));
      tab.choose(selection(LOCAL));

      start(started(OPENROUTER, { kind: 'kept_earlier', reason: 'no' }));

      expect(tab.shown()?.configuration_id).toBe('open_router');
      expect(tab.forStart()).toEqual(selection(OPENROUTER));
    });

    it('follows the default again after a tab without an earlier pick kept its pair', () => {
      start(started(SUBSCRIPTION));
      tab.choose(selection(LOCAL));

      start(started(SUBSCRIPTION, { kind: 'kept_earlier', reason: 'no' }));

      expect(tab.shown()?.configuration_id).toBe('anthropic_oauth');
      expect(tab.forStart()).toBeNull();
    });

    it('follows the default when the pair cannot start any more', () => {
      tab.choose(selection(OPENROUTER));
      start(started(OPENROUTER));

      start(started(SUBSCRIPTION, { kind: 'on_default', reason: 'removed' }));

      expect(tab.shown()?.configuration_id).toBe('anthropic_oauth');
      expect(tab.forStart()).toBeNull();
      expect(tab.ofCard()).toBeNull();
    });

    it('a conversation the default took over keeps the default as its pair', () => {
      conversationOn(OPENROUTER, 'sess-1');
      tab.continues('sess-1');

      start(started(SUBSCRIPTION, { kind: 'on_default', reason: 'removed' }));

      expect(tab.ofCard()).toEqual(selection(SUBSCRIPTION));
    });
  });

  describe('answers that arrive late', () => {
    it('an answer about the process a start replaces changes nothing', () => {
      conversationOn(OPENROUTER, 'sess-1');
      tab.continues('sess-2');
      tab.starting();

      answer(running(OPENROUTER, 'sess-1'));

      expect(tab.shown()).toBeNull();
    });

    it('a read that began before the start does not undo what the start answered', () => {
      const read = tab.beginRead();
      start(started(LOCAL));

      tab.answered(read, nextNewChat(SUBSCRIPTION));

      expect(tab.shown()?.configuration_id).toBe('local');
    });

    it('a read that began before a switch was accepted does not bring the old model back', () => {
      conversationOn(OPENROUTER, 'sess-1');
      const pick = tab.pick(model(OPENROUTER, 'vendor/y'));
      const read = tab.beginRead();
      tab.accepted(pick);

      tab.answered(read, running(OPENROUTER, 'sess-1'));

      expect(tab.shown()?.model).toBe('vendor/y');
    });

    it('an older read does not replace a newer one', () => {
      const older = tab.beginRead();
      answer(nextNewChat(LOCAL));

      tab.answered(older, nextNewChat(SUBSCRIPTION));

      expect(tab.shown()?.configuration_id).toBe('local');
    });
  });

  it('a conversation the backend kept gets back its pair and the pick that waited', () => {
    conversationOn(OPENROUTER, 'sess-1');
    const pick = tab.pick(model(OPENROUTER, 'vendor/y'));
    const kept = tab.snapshot();
    tab.continues('sess-2');

    tab.returnTo(kept);

    expect(tab.ofCard()?.model).toBe('vendor/x');
    expect(tab.waitingPick()).toEqual(pick);
  });

  it('a pick made since the snapshot stays when the conversation comes back', () => {
    conversationOn(OPENROUTER, 'sess-1');
    tab.pick(model(OPENROUTER, 'vendor/y'));
    const kept = tab.snapshot();
    tab.continues('sess-2');
    const later = tab.pick(model(OPENROUTER, 'vendor/z'));

    tab.returnTo(kept);

    expect(tab.waitingPick()).toEqual(later);
  });

  it('names its pair at the next start once the backend dropped the session', () => {
    conversationOn(OPENROUTER, 'sess-1');

    tab.sessionDropped();
    tab.continues('sess-1');

    expect(tab.forStart()).toEqual(selection(OPENROUTER));
  });

  it('a new session id of the same process keeps the pair and the pick', () => {
    conversationOn(OPENROUTER, 'sess-1');
    tab.keep(tab.pick(model(OPENROUTER, 'vendor/y')));

    tab.identified('sess-2');

    expect(tab.forStart()?.model).toBe('vendor/y');
  });

  it('names the configuration of a chosen pair once its description is known', () => {
    tab.choose(selection(LOCAL));

    expect(tab.undescribed()).toBe(true);
    expect(tab.kind()).toBeNull();

    tab.describe(LOCAL.configuration ? [LOCAL.configuration] : []);

    expect(tab.undescribed()).toBe(false);
    expect(tab.shown()?.configuration?.name).toBe('name of local');
    expect(tab.kind()).toBe('local');
  });

  it('gives the window of the model the conversation runs, not of a pick that waits', () => {
    conversationOn(LOCAL, 'sess-1');

    tab.pick(model({ ...LOCAL, context_tokens: 32_768 }, 'local/b'));

    expect(tab.window()).toBe(8_192);
  });
});
