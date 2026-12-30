import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { DEFAULT_ALIAS } from './model-picker.service';
import { TestBed } from '@angular/core/testing';
import {
  ChatStateService,
  CHAT_TAB_CLOSED,
  MAX_CHAT_TABS,
  NEW_CHAT_TAB_LIMIT,
  NEW_CONVERSATION_BUSY,
  SESSION_KEPT_MARKER,
  modelSwitchRefused,
} from './chat-state.service';
import { ProjectStateService } from './project-state.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { SlashService } from '../chat/slash/slash.service';
import { PlanUsageService } from './plan-usage.service';
import { MockTauriService, MOCK_BUNDLE_RECONCILE_DONE } from '../testing/mock-tauri.service';
import { createDeferred, type Deferred } from '../testing/deferred';
import { makeMockLogger } from '../testing/mock-logger';
import { CLAUDE_MODEL_SWITCH_FAILED_EVENT } from '../models/claude-control';
import { CHAT_SESSION_EVENT, type ChatSessionEventKind } from '../models/notifications';
import { CHAT_TITLE_CHANGED_EVENT } from '../models/chat';
import { DEFAULT_CONTEXT_TOKENS } from '../models/llm';
import { SETTLED_PENDING_CHANGES } from '../testing/pending-changes';

const APPLIED = { status: 'applied', applied: ['claude'], note: null };

describe('ChatStateService', () => {
  let service: ChatStateService;
  let mockTauri: MockTauriService;
  let mockLogger: ReturnType<typeof makeMockLogger>;

  beforeEach(() => {
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();
    const invoke = mockTauri.invoke.bind(mockTauri);
    mockTauri.invoke = async <T>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
      const answer = await invoke<T>(cmd, args);
      if (cmd === 'switch_chat_model' && answer === undefined) {
        return { outcome: 'confirmed' } as T;
      }
      return answer;
    };

    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'list_projects':
          return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
        case 'get_bundle_reconcile_state':
          return MOCK_BUNDLE_RECONCILE_DONE;
        case 'run_system_check':
          return undefined;
        case 'check_containers_running':
          return true;
        case 'start_containers':
          return undefined;
        case 'get_auth_status':
          return {
            api_key_configured: false,
            oauth_authenticated: true,
            needs_anthropic_auth: true,
            provider_configured: true,
          };
        case 'get_pending_changes':
          return SETTLED_PENDING_CHANGES;
        case 'start_chat':
          return undefined;
        case 'send_message':
          return undefined;
        case 'apply_pending_changes':
          return { status: 'applied', applied: ['claude'], note: null };
        default:
          return undefined;
      }
    };

    TestBed.configureTestingModule({
      providers: [
        ChatStateService,
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
      ],
    });

    service = TestBed.inject(ChatStateService);

    service._setState({ messages: [], currentBlocks: [], sessionStats: null });
    service.isStreaming = false;
  });

  describe('setupStreamListener error handling', () => {
    it('surfaces stream listener error to projectState when running in Tauri', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      mockTauri.isRunningInTauri = () => true;
      mockTauri.listen = async () => {
        throw new Error('WebSocket unavailable');
      };

      await service.init();
      expect(projectState.status()).toBe('error');
      expect(projectState.error).toContain('Failed to set up stream listener');
    });

    it('ignores listen failure when not running inside Tauri', async () => {
      mockTauri.listen = async () => {
        throw new Error('Tauri not available');
      };

      await service.init();
      expect(service).toBeTruthy();
    });
  });

  describe('listener wiring', () => {
    it('attaches the stream listener before the session starts', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_chat') return undefined;
        if (cmd === 'list_projects')
          return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
        if (cmd === 'get_bundle_reconcile_state') return MOCK_BUNDLE_RECONCILE_DONE;
        if (cmd === 'check_containers_running') return true;
        return undefined;
      };
      const order: string[] = [];
      vi.spyOn(mockTauri, 'listen').mockImplementation(async (event: string) => {
        order.push(`listen:${event}`);
        return () => undefined;
      });
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
        order.push(`invoke:${cmd}`);
        return mockTauri.invokeHandler(cmd, args);
      });

      await service.init();
      await vi.waitFor(() => expect(order).toContain('invoke:start_chat'));

      expect(order.indexOf('listen:chat_stream')).toBeGreaterThanOrEqual(0);
      expect(order.indexOf('listen:chat_stream')).toBeLessThan(order.indexOf('invoke:start_chat'));
    });
  });

  describe('project switching clears state via ProjectStateService', () => {
    it('project_switch_started clears chat state', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();
      service._setState({
        messages: [{ role: 'user', blocks: [{ type: 'text', content: 'old' }], timestamp: 1 }],
      });
      service.isStreaming = true;

      mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
      await new Promise((r) => setTimeout(r, 10));

      expect(service.messages).toEqual([]);
      expect(service.isStreaming).toBe(false);
      expect(service.sessionStats).toBeNull();
    });

    it('project switch clears model so subsequent Result has no model', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();

      service.handleStreamChunk({
        chunk_type: 'SystemInit',
        data: { model: 'claude-opus-4-6' },
      });

      mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
      await new Promise((r) => setTimeout(r, 10));

      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'Hello' } });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0.05 },
      });

      expect(service.sessionStats?.model).toBeUndefined();
    });
  });

  describe('tab id addressing', () => {
    it('passes its tab id to start_chat', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      expect(spy).toHaveBeenCalledWith('start_chat', {
        project: 'test',
        tabId: service.tabId,
        model: DEFAULT_ALIAS,
      });
    });

    it('drops chat_stream chunks addressed to another tab', async () => {
      await service.init();
      service.isStreaming = true;

      mockTauri.dispatchEvent('chat_stream', {
        tab_id: 'not-mine',
        chunk_type: 'Text',
        data: { content: 'x' },
      });

      expect(service.currentBlocks).toEqual([]);
      expect(service.messagesFromState()).toEqual([]);
    });

    it('routes chunks addressed to its own tab', async () => {
      await service.init();

      mockTauri.dispatchEvent('chat_stream', {
        tab_id: service.tabId,
        chunk_type: 'SystemInit',
        data: { model: 'm', session_id: 'sid' },
      });

      expect(service.sessionStats?.session_id).toBe('sid');
    });

    it('starts a fresh session after a project switch reaches ready', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();
      await new Promise((r) => setTimeout(r, 0));
      const spy = vi.spyOn(mockTauri, 'invoke');

      mockTauri.dispatchEvent('project_switch_started', { project: 'test' });
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'test' });

      await vi.waitFor(() => {
        expect(spy).toHaveBeenCalledWith(
          'start_chat',
          expect.objectContaining({ tabId: service.tabId })
        );
      });
    });

    it('does not start a second session on a bare container-restart ready with no prior switching', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();
      await new Promise((r) => setTimeout(r, 0));
      const spy = vi.spyOn(mockTauri, 'invoke');

      await projectState.applyChanges('test', null, true);

      expect(projectState.status()).toBe('ready');
      expect(spy.mock.calls.filter(([cmd]) => cmd === 'start_chat')).toHaveLength(0);
    });
  });

  describe('reset_chat_tabs on a fresh webview boot', () => {
    it('invokes reset_chat_tabs before the first chat session starts', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const order: string[] = [];
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
        order.push(cmd);
        return mockTauri.invokeHandler(cmd, args);
      });

      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      expect(order.indexOf('reset_chat_tabs')).toBeGreaterThanOrEqual(0);
      expect(order.indexOf('reset_chat_tabs')).toBeLessThan(order.indexOf('start_chat'));
    });

    it('does not invoke reset_chat_tabs again on a second init() of the same service instance', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.init();
      await new Promise((r) => setTimeout(r, 0));
      expect(spy.mock.calls.filter(([cmd]) => cmd === 'reset_chat_tabs')).toHaveLength(1);

      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      expect(spy.mock.calls.filter(([cmd]) => cmd === 'reset_chat_tabs')).toHaveLength(1);
    });

    it('logs a warning and still starts the chat session when reset_chat_tabs rejects', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'reset_chat_tabs':
            throw new Error('registry busy');
          case 'start_chat':
            return undefined;
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'check_containers_running':
            return true;
          default:
            return undefined;
        }
      };
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('reset_chat_tabs'));
      expect(spy).toHaveBeenCalledWith(
        'start_chat',
        expect.objectContaining({ tabId: service.tabId })
      );
    });
  });

  describe('saved chat cards', () => {
    const CARD_A = '550e8400-e29b-41d4-a716-446655440000';
    const CARD_B = '550e8400-e29b-41d4-a716-446655440001';
    const CARD_C = '550e8400-e29b-41d4-a716-446655440002';
    const SESSION_A = '6ba7b810-9dad-11d1-80b4-00c04fd430c8';
    const SESSION_B = '6ba7b810-9dad-11d1-80b4-00c04fd430c9';

    type SavedCard = {
      card_id: string;
      project: string;
      session_id: string | null;
      turn_in_progress: boolean;
    };

    function card(id: string, session: string | null, turn = false, project = 'test'): SavedCard {
      return { card_id: id, project, session_id: session, turn_in_progress: turn };
    }

    let calls: { cmd: string; args?: Record<string, unknown> }[];
    let failingSessions: string[];

    function answerWith(saved: SavedCard[], active: string | null): void {
      calls = [];
      failingSessions = [];
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        calls.push({ cmd, args });
        switch (cmd) {
          case 'load_open_cards':
            return { cards: saved, active_card_id: active };
          case 'resume_conversation':
            if (failingSessions.includes(args?.['sessionId'] as string)) {
              throw new Error('transcript gone');
            }
            return undefined;
          case 'get_conversation':
            return { session_id: args?.['sessionId'], messages: [] };
          default:
            return base(cmd, args);
        }
      };
    }

    function invoked(cmd: string): Record<string, unknown>[] {
      return calls.filter((c) => c.cmd === cmd).map((c) => c.args ?? {});
    }

    async function startApp(): Promise<void> {
      await TestBed.inject(ProjectStateService).init();
      await service.init();
      await vi.waitFor(() => expect(service.tabs().size).toBeGreaterThan(0));
      await new Promise((r) => setTimeout(r, 20));
    }

    function savedSnapshots(): { cards: SavedCard[]; active_card_id: string | null }[] {
      return invoked('save_open_cards').map(
        (a) => a['open'] as { cards: SavedCard[]; active_card_id: string | null }
      );
    }

    describe('restore on start', () => {
      it('brings back every card in the saved order with the saved active card', async () => {
        answerWith([card(CARD_A, SESSION_A), card(CARD_B, null), card(CARD_C, SESSION_B)], CARD_B);

        await startApp();

        expect(Array.from(service.tabs().keys())).toEqual([CARD_A, CARD_B, CARD_C]);
        expect(service.activeTabId()).toBe(CARD_B);
        expect(invoked('resume_conversation')).toEqual([
          expect.objectContaining({ sessionId: SESSION_A, tabId: CARD_A }),
          expect.objectContaining({ sessionId: SESSION_B, tabId: CARD_C }),
        ]);
        expect(invoked('start_chat')).toEqual([expect.objectContaining({ tabId: CARD_B })]);
      });

      it('shows a card cut off mid-turn as interrupted and does not send its prompt again', async () => {
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A);

        await startApp();

        const last = service.tabs().get(CARD_A)!.messages.at(-1);
        expect(last?.blocks[0]).toEqual(
          expect.objectContaining({ type: 'error', kind: 'generic' })
        );
        expect(invoked('send_message')).toEqual([]);
      });

      it('leaves a card without an interrupted turn unmarked', async () => {
        answerWith([card(CARD_A, SESSION_A, false)], CARD_A);

        await startApp();

        expect(service.tabs().get(CARD_A)!.messages).toEqual([]);
      });

      it('skips a card whose session cannot be resumed and keeps the others', async () => {
        answerWith([card(CARD_A, SESSION_A), card(CARD_B, SESSION_B)], CARD_A);
        failingSessions.push(SESSION_A);

        await startApp();

        expect(Array.from(service.tabs().keys())).toEqual([CARD_B]);
        expect(service.activeTabId()).toBe(CARD_B);
        expect(invoked('close_chat_tab')).toEqual([expect.objectContaining({ tabId: CARD_A })]);
        expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('skipped a card'));
      });

      it('opens one empty card when no saved card comes back', async () => {
        answerWith([card(CARD_A, SESSION_A)], CARD_A);
        failingSessions.push(SESSION_A);

        await startApp();

        expect(service.tabs().size).toBe(1);
        expect(service.tabs().has(CARD_A)).toBe(false);
        expect(invoked('start_chat')).toEqual([
          expect.objectContaining({ tabId: service.activeTabId() }),
        ]);
      });

      it('skips cards that belong to another project', async () => {
        answerWith([card(CARD_A, SESSION_A, false, 'other'), card(CARD_B, SESSION_B)], CARD_A);

        await startApp();

        expect(Array.from(service.tabs().keys())).toEqual([CARD_B]);
        expect(invoked('resume_conversation')).toEqual([
          expect.objectContaining({ sessionId: SESSION_B }),
        ]);
      });

      it('starts with one empty card when nothing was saved', async () => {
        answerWith([], null);

        await startApp();

        expect(service.tabs().size).toBe(1);
        expect(invoked('resume_conversation')).toEqual([]);
        expect(invoked('start_chat')).toHaveLength(1);
      });

      it('starts with one empty card when the saved cards cannot be loaded', async () => {
        answerWith([], null);
        const answer = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'load_open_cards') throw new Error('unreadable');
          return answer(cmd, args);
        };

        await startApp();

        expect(service.tabs().size).toBe(1);
        expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('load_open_cards'));
      });

      it('does not start the placeholder card while the saved cards come back', async () => {
        answerWith([card(CARD_A, SESSION_A)], CARD_A);
        await TestBed.inject(ProjectStateService).init();

        await Promise.all([service.init(), service.init()]);
        await new Promise((r) => setTimeout(r, 20));

        expect(invoked('start_chat')).toEqual([]);
        expect(invoked('resume_conversation')).toHaveLength(1);
      });
    });

    describe('saving', () => {
      async function startFresh(): Promise<void> {
        answerWith([], null);
        await startApp();
        TestBed.tick();
        await vi.waitFor(() => expect(savedSnapshots().length).toBeGreaterThan(0));
      }

      function latest(): { cards: SavedCard[]; active_card_id: string | null } {
        return savedSnapshots().at(-1)!;
      }

      async function settle(): Promise<void> {
        TestBed.tick();
        await new Promise((r) => setTimeout(r, 0));
      }

      it('saves the first card with the active card', async () => {
        await startFresh();

        expect(latest()).toEqual({
          cards: [card(service.activeTabId(), null)],
          active_card_id: service.activeTabId(),
        });
      });

      it('saves an opened card, its place and the new active card', async () => {
        await startFresh();
        const first = service.activeTabId();

        const second = await service.openTab();
        await settle();

        expect(latest().cards.map((c) => c.card_id)).toEqual([first, second]);
        expect(latest().active_card_id).toBe(second);
      });

      it('saves a closed card out of the list', async () => {
        await startFresh();
        const first = service.activeTabId();
        const second = await service.openTab();

        await service.requestCloseTab(first);
        await settle();

        expect(latest().cards.map((c) => c.card_id)).toEqual([second]);
      });

      it('saves a reorder and a change of the active card', async () => {
        await startFresh();
        const first = service.activeTabId();
        const second = await service.openTab();

        service.moveTab(second, 0);
        service.activateTab(first);
        await settle();

        expect(latest().cards.map((c) => c.card_id)).toEqual([second, first]);
        expect(latest().active_card_id).toBe(first);
      });

      it('saves the session of a card once it has one', async () => {
        await startFresh();

        service.seedSessionId(SESSION_A);
        await settle();

        expect(latest().cards[0].session_id).toBe(SESSION_A);
      });

      it('saves a running turn and the end of it', async () => {
        await startFresh();
        service.seedSessionId(SESSION_A);

        service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'partial' } });
        await settle();
        expect(latest().cards[0].turn_in_progress).toBe(true);

        service.handleStreamChunk({
          chunk_type: 'Result',
          data: {
            session_id: SESSION_A,
            total_cost: 0,
            duration_ms: 1,
            usage: null,
            model_usage: null,
          },
        } as never);
        await settle();
        expect(latest().cards[0].turn_in_progress).toBe(false);
      });

      it('writes nothing new while the cards do not change', async () => {
        await startFresh();
        const before = savedSnapshots().length;

        service.activateTab(service.activeTabId());
        await settle();

        expect(savedSnapshots()).toHaveLength(before);
      });

      it('writes nothing while the saved cards are still coming back', async () => {
        answerWith([card(CARD_A, SESSION_A)], CARD_A);
        const resumed = createDeferred<void>();
        const answer = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'resume_conversation') await resumed.promise;
          return answer(cmd, args);
        };
        await TestBed.inject(ProjectStateService).init();

        await service.init();
        await settle();

        expect(savedSnapshots()).toEqual([]);
        resumed.resolve();
        await vi.waitFor(() => expect(savedSnapshots().length).toBeGreaterThan(0));
        expect(latest().cards).toEqual([card(CARD_A, SESSION_A)]);
      });
    });
  });

  describe('tab registry', () => {
    describe('per-tab model selection', () => {
      it('a pick in one tab never leaks into a sibling tab or its spawn', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const store1 = service.tabs().get(tab1)!;
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await store1.applyModelSelection({
          catalogId: 'claude-haiku-4-5',
          wireId: 'claude-haiku-4-5',
          providerId: 'anthropic',
          kind: 'anthropic_oauth',
          isDefault: false,
          contextTokens: null,
        });
        const tab2 = await service.openTab();
        await new Promise((r) => setTimeout(r, 0));
        const store2 = service.tabs().get(tab2)!;

        expect(store1.tabModel()).toBe('claude-haiku-4-5');
        expect(store2.tabModel()).toBeNull();
        expect(store2.pickedModel()).toBe('');
        expect(invokeSpy).toHaveBeenCalledWith('set_model_pin', {
          projectId: '',
          model: 'claude-haiku-4-5',
        });

        const projectState = TestBed.inject(ProjectStateService);
        projectState.activeProject.set('test');
        projectState.status.set('ready');
        invokeSpy.mockClear();
        await store2.startChatSession();
        const tab2Start = invokeSpy.mock.calls.find(([cmd]) => cmd === 'start_chat');
        expect(tab2Start?.[1]).toEqual({ project: 'test', tabId: tab2, model: DEFAULT_ALIAS });
      });

      it('the composer badge follows the active tab pick per tab', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store1 = service.tabs().get(tab1)!;

        await store1.applyModelSelection({
          catalogId: 'claude-haiku-4-5',
          wireId: 'claude-haiku-4-5',
          providerId: 'anthropic',
          kind: 'anthropic_oauth',
          isDefault: false,
          contextTokens: null,
        });

        service.activateTab(tab1);
        expect(service.pickedModel()).toBe('claude-haiku-4-5');
        service.activateTab(tab2);
        expect(service.pickedModel()).toBe('');
      });
    });

    describe('demux', () => {
      it('routes a chat_stream chunk to the store matching its tab_id and drops unknown tabs', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store1 = service.tabs().get(tab1)!;
        const store2 = service.tabs().get(tab2)!;
        store1.isStreaming = true;
        store2.isStreaming = true;

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab1,
          chunk_type: 'Text',
          data: { content: 'to tab1' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab2,
          chunk_type: 'Text',
          data: { content: 'to tab2' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: 'unknown-tab',
          chunk_type: 'Text',
          data: { content: 'nowhere' },
        });

        expect(store1.currentBlocks).toEqual([{ type: 'text', content: 'to tab1' }]);
        expect(store2.currentBlocks).toEqual([{ type: 'text', content: 'to tab2' }]);
      });

      it('shows the init slash list of the active tab in the picker', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const slash = TestBed.inject(SlashService);
        const list = (name: string) => [
          { name, description: null, argument_hint: null, kind: 'Command' as const, plugin: null },
        ];

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab1,
          chunk_type: 'SystemInit',
          data: { model: 'm', slash_commands: list('one') },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab2,
          chunk_type: 'SystemInit',
          data: { model: 'm', slash_commands: list('two') },
        });

        expect(slash.commands()).toEqual(list('two'));
        service.activateTab(tab1);
        expect(slash.commands()).toEqual(list('one'));
      });

      it('streams two tabs concurrently with no cross-talk', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store1 = service.tabs().get(tab1)!;
        const store2 = service.tabs().get(tab2)!;
        store1.isStreaming = true;
        store2.isStreaming = true;

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab1,
          chunk_type: 'Text',
          data: { content: 'a1' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab2,
          chunk_type: 'Text',
          data: { content: 'b1' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab1,
          chunk_type: 'Text',
          data: { content: 'a2' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab2,
          chunk_type: 'Text',
          data: { content: 'b2' },
        });

        expect(store1.currentBlocks).toEqual([{ type: 'text', content: 'a1a2' }]);
        expect(store2.currentBlocks).toEqual([{ type: 'text', content: 'b1b2' }]);
      });

      it('a background (non-active) tab keeps streaming while it is not the active tab', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);
        const store2 = service.tabs().get(tab2)!;
        store2.isStreaming = true;

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab2,
          chunk_type: 'Text',
          data: { content: 'still going' },
        });

        expect(service.activeTabId()).toBe(tab1);
        expect(store2.currentBlocks).toEqual([{ type: 'text', content: 'still going' }]);
      });

      it('drops a content chunk for a tab that is not itself streaming, even bypass types still apply', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const store1 = service.tabs().get(tab1)!;
        store1.isStreaming = false;

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab1,
          chunk_type: 'Text',
          data: { content: 'dropped' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab1,
          chunk_type: 'SystemInit',
          data: { model: 'm', session_id: 'sid-bypass' },
        });

        expect(store1.currentBlocks).toEqual([]);
        expect(store1.sessionStats?.session_id).toBe('sid-bypass');
      });
    });

    describe('subagent chunks', () => {
      it('reach the store of a tab whose turn already ended, so a background agent can finish', async () => {
        await service.init();
        const tab = service.activeTabId();
        const store = service.tabs().get(tab)!;
        store.isStreaming = false;

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab,
          chunk_type: 'SubagentActivity',
          data: { parent_tool_id: 'a1', tool_id: 's1', tool_name: 'Bash', input_json: '{}' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab,
          chunk_type: 'TaskStatus',
          data: { tool_id: 'a1', status: 'completed', summary: 'done' },
        });

        store._setState({
          messages: [
            {
              role: 'assistant',
              blocks: [
                {
                  type: 'tool_use',
                  tool: {
                    type: 'tool_use',
                    tool_id: 'a1',
                    tool_name: 'Agent',
                    input_json: '{"run_in_background":true}',
                    status: 'done',
                    result: 'Async agent launched',
                    result_is_error: false,
                  },
                },
              ],
              timestamp: 1,
            },
          ],
        });
        expect(store.agentsById().get('a1')).toMatchObject({
          status: 'completed',
          toolCount: 1,
          result: 'done',
        });
      });
    });

    describe('workflow chunks', () => {
      it('reach the store of a tab whose turn already ended', async () => {
        await service.init();
        const tab = service.activeTabId();
        const store = service.tabs().get(tab)!;
        store.isStreaming = false;
        store._setState({
          messages: [
            {
              role: 'assistant',
              blocks: [
                {
                  type: 'tool_use',
                  tool: {
                    type: 'tool_use',
                    tool_id: 'w1',
                    tool_name: 'Workflow',
                    input_json: '{"name":"rec-wf2"}',
                    status: 'done',
                    result: 'Workflow launched in background',
                    result_is_error: false,
                  },
                },
              ],
              timestamp: 1,
            },
          ],
        });

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab,
          chunk_type: 'TaskStatus',
          data: { tool_id: 'w1', status: 'running', summary: '' },
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab,
          chunk_type: 'WorkflowProgress',
          data: {
            tool_id: 'w1',
            phases: [{ index: 1, title: 'Prepare' }],
            agents: [
              {
                label: 'agent-a',
                phase_index: 1,
                state: 'running',
                tool_calls: 0,
                duration_ms: 29,
              },
            ],
          },
        });
        expect(store.workflowsById().get('w1')).toMatchObject({
          status: 'running',
          phaseCounter: 'phase 1/1',
        });

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: tab,
          chunk_type: 'TaskStatus',
          data: { tool_id: 'w1', status: 'completed', summary: '' },
        });
        expect(store.workflowsById().get('w1')?.status).toBe('completed');
      });
    });

    describe('openTab', () => {
      it('creates additional tabs up to MAX_CHAT_TABS and throws beyond the cap', async () => {
        expect(service.tabs().size).toBe(1);
        expect(service.canOpenTab()).toBe(true);

        for (let size = 2; size <= MAX_CHAT_TABS; size++) {
          expect(service.canOpenTab()).toBe(true);
          await service.openTab();
          expect(service.tabs().size).toBe(size);
        }
        expect(service.canOpenTab()).toBe(false);

        await expect(service.openTab()).rejects.toThrow();
        expect(service.tabs().size).toBe(MAX_CHAT_TABS);
      });

      it('activates the newly created tab', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();

        expect(tab2).not.toBe(tab1);
        expect(service.activeTabId()).toBe(tab2);
      });

      it('applies the remembered resume decider to the freshly created store', async () => {
        const decider = vi.fn(() => Promise.resolve('fresh' as const));
        service.setResumeDecider(decider);

        const tab2 = await service.openTab();
        const store2 = service.tabs().get(tab2)!;

        expect((store2 as unknown as { _resumeDecider: unknown })._resumeDecider).toBe(decider);
      });

      it('leaves the freshly created store without a decider when none is registered', async () => {
        const tab2 = await service.openTab();
        const store2 = service.tabs().get(tab2)!;

        expect((store2 as unknown as { _resumeDecider: unknown })._resumeDecider).toBeNull();
      });
    });

    describe('claimTab', () => {
      it('activates an open tab and returns its store', async () => {
        const tab1 = service.activeTabId();
        await service.openTab();

        const store = service.claimTab(tab1);

        expect(service.activeTabId()).toBe(tab1);
        expect(store).toBe(service.tabs().get(tab1));
      });

      it('fails for a closed tab and leaves the active tab as it is', async () => {
        const tab2 = await service.openTab();

        expect(() => service.claimTab('closed-tab')).toThrow(CHAT_TAB_CLOSED);
        expect(service.activeTabId()).toBe(tab2);
      });
    });

    describe('openNewChat', () => {
      const conversation = [
        {
          role: 'user' as const,
          blocks: [{ type: 'text' as const, content: 'kept' }],
          timestamp: 1,
        },
      ];

      beforeEach(() => {
        const projectState = TestBed.inject(ProjectStateService);
        projectState.activeProject.set('test');
        projectState.status.set('ready');
      });

      it('opens a new active tab and leaves the open conversation as it is', async () => {
        const tab1 = service.activeTabId();
        service._setState({ messages: conversation });
        const store1 = service.tabs().get(tab1)!;

        const tab2 = await service.openNewChat();

        expect(tab2).not.toBe(tab1);
        expect(service.tabs().size).toBe(2);
        expect(service.activeTabId()).toBe(tab2);
        expect(store1.messagesFromState()).toHaveLength(1);
      });

      it('opens a new tab while the active tab is still replying', async () => {
        service.isStreaming = true;
        service._setState({ messages: conversation });
        expect(service.isStreamingFromState()).toBe(true);

        expect(service.newChatBlockedReason()).toBe('');
        await service.openNewChat();

        expect(service.tabs().size).toBe(2);
      });

      it('at the tab cap refuses with the tab-limit reason and replaces nothing', async () => {
        while (service.canOpenTab()) await service.openTab();
        const active = service.activeTabId();
        service._setState({ messages: conversation });

        expect(service.newChatBlockedReason()).toBe(NEW_CHAT_TAB_LIMIT);
        await expect(service.openNewChat()).rejects.toThrow(NEW_CHAT_TAB_LIMIT);

        expect(service.tabs().size).toBe(MAX_CHAT_TABS);
        expect(service.activeTabId()).toBe(active);
        expect(service.messagesFromState()).toHaveLength(1);
      });

      it('refuses while no project is ready, opening no tab', async () => {
        TestBed.inject(ProjectStateService).status.set('loading');

        expect(service.newChatBlockedReason()).toBe(NEW_CONVERSATION_BUSY);
        await expect(service.openNewChat()).rejects.toThrow(NEW_CONVERSATION_BUSY);
        expect(service.tabs().size).toBe(1);
      });
    });

    describe('closing a tab', () => {
      it('interrupts a streaming tab, invokes close_chat_tab, disposes it, and activates a neighbor', async () => {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);
        const store1 = service.tabs().get(tab1)!;
        store1.isStreaming = true;
        store1.setResumeDecider(() => Promise.resolve('resume'));

        await service.requestCloseTab(tab1);
        await service.confirmCloseTab();

        expect(invokeSpy).toHaveBeenCalledWith('stop_chat', { tabId: tab1 });
        expect(invokeSpy).toHaveBeenCalledWith('close_chat_tab', { tabId: tab1 });
        expect(service.tabs().has(tab1)).toBe(false);
        expect(service.activeTabId()).toBe(tab2);
        expect((store1 as unknown as { _resumeDecider: unknown })._resumeDecider).toBeNull();
      });

      it('closing a background (non-active) tab leaves the active tab unchanged', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);

        await service.requestCloseTab(tab2);

        expect(service.activeTabId()).toBe(tab1);
        expect(service.tabs().has(tab2)).toBe(false);
        expect(service.tabs().size).toBe(1);
      });

      it('closing the last remaining tab replaces it with a fresh store instead of leaving zero tabs', async () => {
        const tab1 = service.activeTabId();

        await service.requestCloseTab(tab1);

        expect(service.tabs().size).toBe(1);
        expect(service.tabs().has(tab1)).toBe(false);
        expect(service.activeTabId()).not.toBe(tab1);
      });

      it('applies the remembered resume decider to the replacement store when the last tab closes', async () => {
        const decider = vi.fn(() => Promise.resolve('fresh' as const));
        service.setResumeDecider(decider);
        const tab1 = service.activeTabId();

        await service.requestCloseTab(tab1);

        const freshTabId = service.activeTabId();
        const freshStore = service.tabs().get(freshTabId)!;
        expect((freshStore as unknown as { _resumeDecider: unknown })._resumeDecider).toBe(decider);
      });

      it('closing the active rightmost tab activates its left neighbor', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const tab3 = await service.openTab();

        await service.requestCloseTab(tab3);

        expect(service.activeTabId()).toBe(tab2);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab2]);
      });

      it('closing the active middle tab activates its right neighbor', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const tab3 = await service.openTab();
        service.activateTab(tab2);

        await service.requestCloseTab(tab2);

        expect(service.activeTabId()).toBe(tab3);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab3]);
      });

      it('closing the active leftmost tab activates its right neighbor after a reorder', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const tab3 = await service.openTab();
        service.moveTab(tab3, 0);
        service.activateTab(tab3);

        await service.requestCloseTab(tab3);

        expect(service.activeTabId()).toBe(tab1);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab2]);
      });

      it('removes the tab from the strip before the backend close answers', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        let answerClose: () => void = () => undefined;
        const handler = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
          if (cmd === 'close_chat_tab') {
            return new Promise<undefined>((resolve) => {
              answerClose = () => resolve(undefined);
            });
          }
          return handler(cmd, args);
        };

        let closed = false;
        const closing = service.requestCloseTab(tab2).then(() => (closed = true));

        expect(service.tabs().has(tab2)).toBe(false);
        expect(service.activeTabId()).toBe(tab1);
        await Promise.resolve();
        expect(closed).toBe(false);

        answerClose();
        await closing;
        expect(closed).toBe(true);
      });

      it('stops the closed store from escaping side effects before the backend close answers', async () => {
        await service.openTab();
        const tab2 = service.activeTabId();
        const store2 = service.tabs().get(tab2)!;
        const handler = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
          if (cmd === 'close_chat_tab') return new Promise<undefined>(() => undefined);
          return handler(cmd, args);
        };

        void service.requestCloseTab(tab2);

        expect((store2 as unknown as { _disposed: boolean })._disposed).toBe(true);
      });

      it('holds a new tab until the closing tab has left the backend registry', async () => {
        await service.openTab();
        const tab3 = await service.openTab();
        let answerClose: () => void = () => undefined;
        const handler = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
          if (cmd === 'close_chat_tab') {
            return new Promise<undefined>((resolve) => {
              answerClose = () => resolve(undefined);
            });
          }
          return handler(cmd, args);
        };

        const closing = service.requestCloseTab(tab3);
        const opening = service.openTab();
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(service.tabs().size).toBe(2);

        answerClose();
        await closing;
        const tab4 = await opening;

        expect(service.tabs().size).toBe(3);
        expect(service.activeTabId()).toBe(tab4);
      });

      it('holds a resume until the closing tab has left the backend registry', async () => {
        const tab2 = await service.openTab();
        let answerClose: () => void = () => undefined;
        const handler = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
          if (cmd === 'close_chat_tab') {
            return new Promise<undefined>((resolve) => {
              answerClose = () => resolve(undefined);
            });
          }
          return handler(cmd, args);
        };
        const resumeSpy = vi.spyOn(service.activeStore(), 'resumeConversation');

        const closing = service.requestCloseTab(tab2);
        const resuming = service.openConversation('sid-closed');
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(resumeSpy).not.toHaveBeenCalled();

        answerClose();
        await closing;
        await resuming;
      });

      it('is a no-op for an unknown tab id', async () => {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        const tab1 = service.activeTabId();

        await service.requestCloseTab('does-not-exist');

        expect(service.tabs().size).toBe(1);
        expect(service.activeTabId()).toBe(tab1);
        expect(invokeSpy).not.toHaveBeenCalledWith('close_chat_tab', expect.anything());
      });
    });

    describe('requestCloseTab', () => {
      it('closes an idle tab at once without asking', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();

        await service.requestCloseTab(tab2);

        expect(service.closeRequest()).toBeNull();
        expect(service.tabs().has(tab2)).toBe(false);
        expect(service.activeTabId()).toBe(tab1);
      });

      it('waits for confirmation while a response is in progress and keeps the tab open', async () => {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        const tab1 = service.activeTabId();
        await service.openTab();
        service.tabs().get(tab1)!.isStreaming = true;

        await service.requestCloseTab(tab1);

        expect(service.closeRequest()).toBe(tab1);
        expect(service.tabs().has(tab1)).toBe(true);
        expect(invokeSpy).not.toHaveBeenCalledWith('close_chat_tab', expect.anything());
        expect(invokeSpy).not.toHaveBeenCalledWith('stop_chat', expect.anything());
      });

      it('asks for an inactive working tab and closes that tab on confirmation, not the active one', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.tabs().get(tab1)!.isStreaming = true;

        await service.requestCloseTab(tab1);
        await service.confirmCloseTab();

        expect(service.tabs().has(tab1)).toBe(false);
        expect(service.tabs().has(tab2)).toBe(true);
        expect(service.activeTabId()).toBe(tab2);
      });

      it('stops the work and clears the request when the close is confirmed', async () => {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        const tab1 = service.activeTabId();
        await service.openTab();
        service.tabs().get(tab1)!.isStreaming = true;
        await service.requestCloseTab(tab1);

        await service.confirmCloseTab();

        expect(service.closeRequest()).toBeNull();
        expect(invokeSpy).toHaveBeenCalledWith('stop_chat', { tabId: tab1 });
        expect(invokeSpy).toHaveBeenCalledWith('close_chat_tab', { tabId: tab1 });
      });

      it('keeps the tab and clears the request when the close is cancelled', async () => {
        const tab1 = service.activeTabId();
        service.tabs().get(tab1)!.isStreaming = true;
        await service.requestCloseTab(tab1);

        service.cancelCloseTab();

        expect(service.closeRequest()).toBeNull();
        expect(service.tabs().has(tab1)).toBe(true);
        expect(service.tabs().get(tab1)!.isStreaming).toBe(true);
      });

      it('replaces the last working tab with a fresh one on confirmation', async () => {
        const tab1 = service.activeTabId();
        service.tabs().get(tab1)!.isStreaming = true;
        await service.requestCloseTab(tab1);

        await service.confirmCloseTab();

        expect(service.tabs().size).toBe(1);
        expect(service.tabs().has(tab1)).toBe(false);
      });

      it('yields no request once its tab is gone', async () => {
        await TestBed.inject(ProjectStateService).init();
        await service.init();
        const tab1 = service.activeTabId();
        service.tabs().get(tab1)!.isStreaming = true;
        await service.requestCloseTab(tab1);
        expect(service.closeRequest()).toBe(tab1);

        mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
        await new Promise((r) => setTimeout(r, 10));

        expect(service.tabs().has(tab1)).toBe(false);
        expect(service.closeRequest()).toBeNull();
      });

      it('does nothing on confirmation without a pending request', async () => {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.confirmCloseTab();

        expect(service.tabs().size).toBe(1);
        expect(invokeSpy).not.toHaveBeenCalledWith('close_chat_tab', expect.anything());
      });
    });

    describe('a pick persists the project default for new tabs', () => {
      it('propagates a concrete pick and the Default row to later tabs, never re-reading the pin for a tab that already resolved one', async () => {
        let pin: string | null = 'claude-sonnet-5';
        const handler = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
          if (cmd === 'get_model_pin') return pin;
          if (cmd === 'set_model_pin') {
            pin = args?.['model'] as string;
            return undefined;
          }
          if (cmd === 'clear_model_pin') {
            pin = null;
            return undefined;
          }
          return handler(cmd, args);
        };
        await TestBed.inject(ProjectStateService).init();
        await service.init();
        await new Promise((resolve) => setTimeout(resolve, 0));
        const tab1 = service.activeTabId();
        expect(service.launchModel()).toBe('claude-sonnet-5');

        await service.applyModelSelection({
          catalogId: 'claude-opus-5-5',
          wireId: 'claude-opus-5-5[1m]',
          providerId: 'anthropic',
          kind: 'anthropic_oauth',
          isDefault: false,
          contextTokens: 1_000_000,
        });
        expect(pin).toBe('claude-opus-5-5[1m]');
        expect(service.tabs().get(tab1)!.tabModel()).toBe('claude-opus-5-5[1m]');

        const tab2 = await service.openTab();
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(service.activeTabId()).toBe(tab2);
        expect(service.launchModel()).toBe('claude-opus-5-5[1m]');

        pin = 'claude-fable-5';
        expect(service.tabs().get(tab1)!.launchModel()).toBe('claude-opus-5-5[1m]');
        expect(service.tabs().get(tab2)!.launchModel()).toBe('claude-opus-5-5[1m]');

        const tab3 = await service.openTab();
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(service.tabs().get(tab3)!.launchModel()).toBe('claude-fable-5');

        await service.applyModelSelection({
          catalogId: 'claude-sonnet-5',
          wireId: 'claude-sonnet-5',
          providerId: 'anthropic',
          kind: 'anthropic_oauth',
          isDefault: true,
          contextTokens: 200_000,
        });
        expect(pin).toBeNull();

        const tab4 = await service.openTab();
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(service.tabs().get(tab4)!.launchModel()).toBe(DEFAULT_ALIAS);
      });
    });

    describe('moveTab', () => {
      it('moves a tab to the given position and keeps the active tab', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const tab3 = await service.openTab();

        service.moveTab(tab1, 2);

        expect(Array.from(service.tabs().keys())).toEqual([tab2, tab3, tab1]);
        expect(service.activeTabId()).toBe(tab3);
      });

      it('moves a tab leftwards', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const tab3 = await service.openTab();

        service.moveTab(tab3, 0);

        expect(Array.from(service.tabs().keys())).toEqual([tab3, tab1, tab2]);
      });

      it('clamps an index past either end of the strip', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();

        service.moveTab(tab1, 99);
        expect(Array.from(service.tabs().keys())).toEqual([tab2, tab1]);

        service.moveTab(tab1, -5);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab2]);
      });

      it('leaves the strip untouched for an unknown tab id or an unchanged position', async () => {
        const tab1 = service.activeTabId();
        await service.openTab();
        const before = service.tabs();

        service.moveTab('does-not-exist', 0);
        service.moveTab(tab1, 0);

        expect(service.tabs()).toBe(before);
      });

      it('keeps every store bound to its own tab id', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store1 = service.tabs().get(tab1)!;
        const store2 = service.tabs().get(tab2)!;

        service.moveTab(tab2, 0);

        expect(service.tabs().get(tab1)).toBe(store1);
        expect(service.tabs().get(tab2)).toBe(store2);
      });
    });

    describe('activateTab', () => {
      it('switches the active tab', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);

        service.activateTab(tab2);

        expect(service.activeTabId()).toBe(tab2);
      });

      it('is a no-op for an unknown tab id', () => {
        const tab1 = service.activeTabId();

        service.activateTab('does-not-exist');

        expect(service.activeTabId()).toBe(tab1);
      });

      it('re-points facade computed signals to the newly active store', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store2 = service.tabs().get(tab2)!;
        store2.handleStreamChunk({ chunk_type: 'Text', data: { content: 'hello from tab2' } });
        store2.handleStreamChunk({
          chunk_type: 'Result',
          data: { session_id: 'tab2-sess', total_cost: 0 },
        });
        service.activateTab(tab1);

        expect(service.hasConversation()).toBe(false);

        service.activateTab(tab2);

        expect(service.hasConversation()).toBe(true);
        expect(service.messagesFromState()[0]?.blocks[0]).toEqual({
          type: 'text',
          content: 'hello from tab2',
        });
      });
    });

    describe('openConversation (resume rule)', () => {
      it('branch 1: activates the tab that already owns the session instead of resuming again', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store2 = service.tabs().get(tab2)!;
        store2.seedSessionId('owned-session');
        service.activateTab(tab1);
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('owned-session');

        expect(service.activeTabId()).toBe(tab2);
        expect(invokeSpy).not.toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'owned-session' })
        );
      });

      it('branch 1: reconnects an owning tab whose backend session already ended, instead of only reactivating it', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store2 = service.tabs().get(tab2)!;
        store2.seedSessionId('ended-owned-session');
        service.activateTab(tab1);
        store2.markSessionEnded();
        expect(store2.sessionEnded()).toBe(true);

        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_conversation') {
            return { session_id: 'ended-owned-session', messages: [] };
          }
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('ended-owned-session');

        expect(service.activeTabId()).toBe(tab2);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'ended-owned-session', tabId: tab2 })
        );
        expect(store2.sessionEnded()).toBe(false);
      });

      it('branch 1: activates the tab the backend registry names as the transcript owner when the frontend ids do not match', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);
        mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
          if (cmd === 'tab_owning_transcript') {
            return args?.['sessionId'] === 'backend-owned' ? tab2 : null;
          }
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('backend-owned');

        expect(service.activeTabId()).toBe(tab2);
        expect(service.tabs().size).toBe(2);
        expect(invokeSpy).not.toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'backend-owned' })
        );
      });

      it('branch 1: a backend owner that is no longer an open tab falls through to a new resuming tab', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        await service.openTab();
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'tab_owning_transcript') return 'closed-tab-id';
          if (cmd === 'get_conversation') return { session_id: 'orphan-owned', messages: [] };
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('orphan-owned');

        expect(service.tabs().size).toBe(3);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'orphan-owned', tabId: service.activeTabId() })
        );
      });

      it('single tab: never asks the backend for the transcript owner', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_conversation') return { session_id: 'solo', messages: [] };
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('solo');

        expect(invokeSpy.mock.calls.map(([cmd]) => cmd)).not.toContain('tab_owning_transcript');
      });

      it('branch 1: also matches a tab that only optimistically claims the session', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store2 = service.tabs().get(tab2)!;
        (store2 as unknown as { _optimisticSessionId: string | null })._optimisticSessionId =
          'optimistic-session';
        service.activateTab(tab1);

        await service.openConversation('optimistic-session');

        expect(service.activeTabId()).toBe(tab2);
      });

      it('a busy sole tab opens a new tab and resumes there, because the tab bar is visible', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        const tab1 = service.activeTabId();
        const active = service.tabs().get(tab1)!;
        active.isStreaming = true;
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_conversation') return { session_id: 'single-busy', messages: [] };
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('single-busy');

        expect(service.tabs().size).toBe(2);
        const newTabId = service.activeTabId();
        expect(newTabId).not.toBe(tab1);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'single-busy', tabId: newTabId })
        );
      });

      it('pristine active tab: opens a new tab and resumes there instead of reusing the pristine tab', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        const tab1 = service.activeTabId();
        expect(service.hasConversation()).toBe(false);
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_conversation') return { session_id: 'resume-me', messages: [] };
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('resume-me');

        expect(service.tabs().size).toBe(2);
        const newTabId = service.activeTabId();
        expect(newTabId).not.toBe(tab1);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'resume-me', tabId: newTabId })
        );
      });

      it('busy active tab: with 2+ tabs already open, opens a new resuming tab under the cap', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        const tab2 = await service.openTab();
        expect(service.tabs().size).toBe(2);
        const active = service.tabs().get(tab2)!;
        active.isStreaming = true;
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_conversation') return { session_id: 'resume-new-tab', messages: [] };
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('resume-new-tab');

        expect(service.tabs().size).toBe(3);
        const newTabId = service.activeTabId();
        expect(newTabId).not.toBe(tab2);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'resume-new-tab', tabId: newTabId })
        );
      });

      it('busy active tab: applies the remembered resume decider to the freshly opened resuming tab', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        const decider = vi.fn(() => Promise.resolve('fresh' as const));
        service.setResumeDecider(decider);
        const tab2 = await service.openTab();
        const active = service.tabs().get(tab2)!;
        active.isStreaming = true;
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_conversation') {
            return { session_id: 'resume-new-tab-decider', messages: [] };
          }
          return undefined;
        };

        await service.openConversation('resume-new-tab-decider');

        const newTabId = service.activeTabId();
        expect(newTabId).not.toBe(tab2);
        const newStore = service.tabs().get(newTabId)!;
        expect((newStore as unknown as { _resumeDecider: unknown })._resumeDecider).toBe(decider);
      });

      it('at cap: resumes into the active tab in place, even while busy', async () => {
        TestBed.inject(ProjectStateService).activeProject.set('test');
        const tab1 = service.activeTabId();
        const active = service.tabs().get(tab1)!;
        active.isStreaming = true;
        while (service.canOpenTab()) await service.openTab();
        service.activateTab(tab1);
        expect(service.tabs().size).toBe(MAX_CHAT_TABS);
        expect(service.canOpenTab()).toBe(false);

        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_conversation') return { session_id: 'cap-resume', messages: [] };
          return undefined;
        };
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('cap-resume');

        expect(service.tabs().size).toBe(MAX_CHAT_TABS);
        expect(service.activeTabId()).toBe(tab1);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'cap-resume', tabId: tab1 })
        );
      });

      it('resumeConversation is an alias for openConversation', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store2 = service.tabs().get(tab2)!;
        store2.seedSessionId('via-alias');
        service.activateTab(tab1);

        await service.resumeConversation('via-alias');

        expect(service.activeTabId()).toBe(tab2);
      });
    });

    describe('project switch disposes every tab', () => {
      it('leaves exactly one fresh tab and clears every prior store', async () => {
        const projectState = TestBed.inject(ProjectStateService);
        await projectState.init();
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        const store1 = service.tabs().get(tab1)!;
        const store2 = service.tabs().get(tab2)!;
        store1.setResumeDecider(() => Promise.resolve('resume'));
        store2.setResumeDecider(() => Promise.resolve('resume'));

        mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
        await new Promise((r) => setTimeout(r, 10));

        expect(service.tabs().size).toBe(1);
        expect(service.tabs().has(tab1)).toBe(false);
        expect(service.tabs().has(tab2)).toBe(false);
        expect((store1 as unknown as { _resumeDecider: unknown })._resumeDecider).toBeNull();
        expect((store2 as unknown as { _resumeDecider: unknown })._resumeDecider).toBeNull();
      });
    });

    describe('restart-complete flags background tabs', () => {
      type RestartInternal = {
        notifyRestartBegin(): Promise<void>;
      };

      async function fireRestart(projectState: ProjectStateService): Promise<void> {
        await (projectState as unknown as RestartInternal).notifyRestartBegin();
        projectState.notifyRestartComplete();
        await new Promise((r) => setTimeout(r, 0));
      }

      it('resumes a background tab with a session as well as the active tab', async () => {
        const projectState = TestBed.inject(ProjectStateService);
        await projectState.init();
        projectState.activeProject.set('test');
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);
        const store2 = service.tabs().get(tab2)!;
        store2.seedSessionId('bg-session');
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await fireRestart(projectState);

        await vi.waitFor(() =>
          expect(invokeSpy).toHaveBeenCalledWith(
            'resume_conversation',
            expect.objectContaining({ sessionId: 'bg-session', tabId: tab2 })
          )
        );
        expect(store2.sessionEnded()).toBe(false);
        expect(service.tabs().get(tab1)!.sessionEnded()).toBe(false);
      });

      it('flags a background tab whose resume fails as sessionEnded', async () => {
        const projectState = TestBed.inject(ProjectStateService);
        await projectState.init();
        projectState.activeProject.set('test');
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);
        const store2 = service.tabs().get(tab2)!;
        store2.seedSessionId('bg-session');
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'resume_conversation') throw new Error('transcript gone');
          return undefined;
        };

        await fireRestart(projectState);

        await vi.waitFor(() => expect(store2.sessionEnded()).toBe(true));
      });

      it('does not flag a fresh never-used background tab', async () => {
        const projectState = TestBed.inject(ProjectStateService);
        await projectState.init();
        projectState.activeProject.set('test');
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);
        const store2 = service.tabs().get(tab2)!;
        expect(store2.lastKnownSessionId).toBeNull();
        expect(store2.optimisticSessionId).toBeNull();

        await fireRestart(projectState);

        expect(store2.sessionEnded()).toBe(false);
      });

      it('ends the running turn of a streaming background tab before it resumes', async () => {
        const projectState = TestBed.inject(ProjectStateService);
        await projectState.init();
        projectState.activeProject.set('test');
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab();
        service.activateTab(tab1);
        const store2 = service.tabs().get(tab2)!;
        store2.seedSessionId('bg-streaming');
        store2.handleStreamChunk({ chunk_type: 'Text', data: { content: 'partial' } });
        expect(store2.isStreaming).toBe(true);
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'resume_conversation') throw new Error('transcript gone');
          return undefined;
        };

        await fireRestart(projectState);

        await vi.waitFor(() => expect(store2.sessionEnded()).toBe(true));
        expect(store2.isStreaming).toBe(false);
        expect(store2.currentBlocks).toEqual([]);
      });
    });
  });

  describe('session flows the service listeners drive', () => {
    const haikuPick = {
      catalogId: 'claude-haiku-4-5',
      wireId: 'claude-haiku-4-5',
      providerId: 'anthropic',
      kind: 'anthropic_oauth',
      isDefault: false,
      contextTokens: null,
    };

    function indexOfCall(calls: unknown[][], match: (cmd: string, args: unknown) => boolean) {
      return calls.findIndex(([cmd, args]) => match(cmd as string, args));
    }

    const appliedEffort = (level: string) => (cmd: string, args: unknown) =>
      cmd === 'apply_chat_effort' &&
      JSON.stringify(args) === JSON.stringify({ project: 'test', tabId: service.tabId, level });

    const switchedModel = (cmd: string) => cmd === 'switch_chat_model';

    const rejected = (message: string) => async () => {
      throw new Error(message);
    };

    function liveConversation(apply: () => Promise<unknown> = async () => undefined): void {
      TestBed.inject(ProjectStateService).activeProject.set('test');
      TestBed.inject(ProjectStateService).status.set('ready');
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_chat_effort' ? apply() : undefined;
      service.handleStreamChunk({
        chunk_type: 'SystemInit',
        data: { model: 'claude-fable-5', session_id: 'sess-live' },
      });
      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'Hello' } });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'sess-live' },
      } as never);
    }

    function overrideInvoke(cmd: string, answer: () => Promise<unknown>): void {
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (c, args) => (c === cmd ? answer() : base(c, args));
    }

    function installFailingSendWithPendingRetryStart(activeProject = 'test') {
      const pendingRetryStart = createDeferred();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        switch (cmd) {
          case 'send_message':
            if (calls.filter((c) => c === 'send_message').length === 1) {
              throw new Error('session exited (exit status: 1)');
            }
            return undefined;
          case 'start_chat':
            return pendingRetryStart.promise;
          case 'list_projects':
            return {
              projects: [{ name: activeProject, dir: `/tmp/${activeProject}` }],
              active_project: activeProject,
            };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: true,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          case 'get_pending_changes':
            return SETTLED_PENDING_CHANGES;
          default:
            return undefined;
        }
      };
      return { pendingRetryStart, calls };
    }

    it("does not send after a project switch failed back during the retry's own start", async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const { pendingRetryStart, calls } = installFailingSendWithPendingRetryStart();

      const sending = service.sendMessage('written before the switch');
      await vi.waitFor(() => {
        expect(calls).toContain('start_chat');
      });
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_failed', { project: 'test', error: 'switch failed' });
      pendingRetryStart.resolve();
      await sending;

      expect(projectState.activeProject()).toBe('test');
      expect(calls.filter((c) => c === 'send_message')).toHaveLength(1);
      expect(service.isStreaming).toBe(false);
    });

    it('gives up when the dying session reports its end while the retry looks up the project', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const pendingLookup = createDeferred();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        switch (cmd) {
          case 'send_message':
            throw new Error('Broken pipe (os error 32)');
          case 'list_projects':
            if (calls.includes('send_message')) await pendingLookup.promise;
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'check_containers_running':
            return true;
          default:
            return undefined;
        }
      };

      const sending = service.sendMessage('hello');
      await vi.waitFor(() => {
        expect(calls.lastIndexOf('list_projects')).toBeGreaterThan(calls.indexOf('send_message'));
      });
      mockTauri.dispatchEvent('chat_stream', {
        tab_id: service.tabId,
        chunk_type: 'Error',
        data: { content: 'Claude session ended unexpectedly', turn_ended: false },
      });
      pendingLookup.resolve();
      await sending;

      expect(calls).not.toContain('start_chat');
      expect(calls.filter((c) => c === 'send_message')).toHaveLength(1);
      expect(service.isStreaming).toBe(false);
      const lastMsg = service.messages[service.messages.length - 1];
      expect((lastMsg.blocks[0] as { content: string }).content).toContain(
        'Claude session ended unexpectedly'
      );
    });

    it('ignores stream output of the replaced process while a session start is in flight', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const pendingStart = createDeferred();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_chat') return pendingStart.promise;
        if (cmd === 'list_projects')
          return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
        if (cmd === 'get_bundle_reconcile_state') return MOCK_BUNDLE_RECONCILE_DONE;
        if (cmd === 'check_containers_running') return true;
        return undefined;
      };

      await service.init();
      await vi.waitFor(() => {
        expect(service.sessionStartInFlightFromState()).toBe(true);
      });
      mockTauri.dispatchEvent('chat_stream', {
        tab_id: service.tabId,
        chunk_type: 'QueueDrained',
        data: { session_id: 'sess-old', text: 'queued in the old conversation' },
      });
      mockTauri.dispatchEvent('chat_stream', {
        tab_id: service.tabId,
        chunk_type: 'SystemInit',
        data: { model: 'old-model', session_id: 'sess-old' },
      });

      expect(service.messages).toHaveLength(0);
      expect(service.isStreaming).toBe(false);
      expect(service.lastKnownSessionId).toBeNull();

      pendingStart.resolve();
      await vi.waitFor(() => {
        expect(service.sessionStartInFlightFromState()).toBe(false);
      });
      mockTauri.dispatchEvent('chat_stream', {
        tab_id: service.tabId,
        chunk_type: 'SystemInit',
        data: { model: 'new-model', session_id: 'sess-new' },
      });

      expect(service.lastKnownSessionId).toBe('sess-new');
    });

    it('the Stop a container restart begins with releases no pick', async () => {
      liveConversation();
      await Promise.resolve();
      await service.init();
      service.isStreaming = true;
      await service.applyEffortSelection('xhigh');
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await (
        TestBed.inject(ProjectStateService) as unknown as {
          notifyRestartBegin(): Promise<void>;
        }
      ).notifyRestartBegin();
      await new Promise((r) => setTimeout(r, 0));

      expect(indexOfCall(invokeSpy.mock.calls, (cmd) => cmd === 'stop_chat')).toBeGreaterThan(-1);
      expect(indexOfCall(invokeSpy.mock.calls, (cmd) => cmd === 'apply_chat_effort')).toBe(-1);
    });

    it('a container restart that fails releases the picks it held to the process that kept running', async () => {
      liveConversation();
      await Promise.resolve();
      await service.init();
      service.isStreaming = true;
      await service.applyEffortSelection('xhigh');
      await service.applyModelSelection(haikuPick);
      overrideInvoke('apply_pending_changes', rejected('SecurityCheck failed'));
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await expect(
        TestBed.inject(ProjectStateService).applyChanges('test', null, true)
      ).resolves.toBe('failed');

      await vi.waitFor(() => {
        expect(indexOfCall(invokeSpy.mock.calls, appliedEffort('xhigh'))).toBeGreaterThan(-1);
      });
      const calls = invokeSpy.mock.calls;
      const stopped = indexOfCall(calls, (cmd) => cmd === 'stop_chat');
      const failedRestart = indexOfCall(calls, (cmd) => cmd === 'apply_pending_changes');
      expect(stopped).toBeGreaterThan(-1);
      expect(indexOfCall(calls, switchedModel)).toBeGreaterThan(failedRestart);
      expect(indexOfCall(calls, appliedEffort('xhigh'))).toBeGreaterThan(failedRestart);
      expect(service.pendingModelOverride()).toBeNull();
    });

    it('a project switch clears the composer selection error', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();
      projectState.activeProject.set('test');
      overrideInvoke('set_effort_pin', rejected('config is locked'));
      await service.applyEffortSelection('low');
      expect(service.modelSelectionError()).toContain('config is locked');

      mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
      await new Promise((r) => setTimeout(r, 10));

      expect(service.modelSelectionError()).toBe('');
    });
  });

  describe('resumeConversation across a project switch', () => {
    let projectState: ProjectStateService;
    let calls: string[];
    let resumed: Deferred;

    beforeEach(async () => {
      projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      projectState.status.set('ready');
      await service.init();
      await new Promise((r) => setTimeout(r, 0));
      service.handleStreamChunk({
        chunk_type: 'SystemInit',
        data: { model: 'claude-fable-5', session_id: 'sess-live' },
      });
      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'Hello' } });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'sess-live' },
      } as never);
      calls = [];
      resumed = createDeferred();
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'resume_conversation') return resumed.promise;
        if (cmd === 'get_conversation') {
          return {
            session_id: 'sess-older',
            messages: [
              {
                role: 'user',
                content: 'from the project switched away from',
                timestamp: null,
                blocks: [{ type: 'text', content: 'from the project switched away from' }],
              },
            ],
          };
        }
        return undefined;
      };
    });

    async function resumeAcrossSwitch(): Promise<{ resuming: Promise<boolean> }> {
      const resuming = service.activeStore().resumeConversation('sess-older');
      await vi.waitFor(() => expect(calls).toContain('resume_conversation'));
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other' });
      return { resuming };
    }

    it('a resume the backend refused before the switch landed shows neither its error nor the conversation it kept', async () => {
      const { resuming } = await resumeAcrossSwitch();
      resumed.reject(new Error(`${SESSION_KEPT_MARKER}: container images are still building`));
      await resuming;

      expect(service.messagesFromState()).toEqual([]);
      expect(service.lastKnownSessionId).toBeNull();
      expect(service.sessionStatsFromState()).toBeNull();
    });

    it('a resume that completes after the switch began loads nothing into the chat of the project switched to', async () => {
      const { resuming } = await resumeAcrossSwitch();
      resumed.resolve();
      await resuming;

      expect(calls).not.toContain('get_conversation');
      expect(service.messagesFromState()).toEqual([]);
      expect(service.lastKnownSessionId).toBeNull();
    });

    it('a resume begun while a switch runs never reaches the backend', async () => {
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });

      await service.activeStore().resumeConversation('sess-older');

      expect(calls).not.toContain('resume_conversation');
      expect(service.lastKnownSessionId).toBeNull();
    });
  });

  describe('model switch failures the backend reports on its own', () => {
    it('a switch the backend sent on its own and Claude Code refused shows in the composer of its project only', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();

      mockTauri.dispatchEvent(CLAUDE_MODEL_SWITCH_FAILED_EVENT, {
        project: 'other',
        tab_id: service.tabId,
        model: 'my-ollama/llama4',
        reason: 'model not found',
      });
      expect(service.modelSelectionError()).toBe('');

      mockTauri.dispatchEvent(CLAUDE_MODEL_SWITCH_FAILED_EVENT, {
        project: 'test',
        tab_id: service.tabId,
        model: 'my-ollama/llama4',
        reason: 'model not found',
      });
      expect(service.modelSelectionError()).toBe(modelSwitchRefused('model not found'));
    });

    it('routes the failure to the tab whose session was switched, never to the active tab', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();
      const background = service.activeTabId();
      const active = await service.openTab();
      expect(service.activeTabId()).toBe(active);

      mockTauri.dispatchEvent(CLAUDE_MODEL_SWITCH_FAILED_EVENT, {
        project: 'test',
        tab_id: background,
        model: 'claude-haiku-4-5',
        reason: 'model not found',
      });

      expect(service.modelSelectionError()).toBe('');
      expect(service.tabs().get(background)?.modelSelectionError()).toBe(
        modelSwitchRefused('model not found')
      );
    });

    it('ignores a failure addressed to a tab that no longer exists', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();

      mockTauri.dispatchEvent(CLAUDE_MODEL_SWITCH_FAILED_EVENT, {
        project: 'test',
        tab_id: 'closed-tab',
        model: 'claude-haiku-4-5',
        reason: 'model not found',
      });

      for (const store of service.tabs().values()) {
        expect(store.modelSelectionError()).toBe('');
      }
    });
  });

  describe('unseen session events', () => {
    const DWELL_MS = 500;

    afterEach(() => {
      vi.useRealTimers();
    });

    async function twoTabs(): Promise<{ background: string; active: string }> {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();
      const background = service.activeTabId();
      const active = await service.openTab();
      talk(background);
      talk(active);
      service.setChatViewOpen(true);
      vi.useFakeTimers();
      return { background, active };
    }

    function talk(tabId: string): void {
      const store = service.tabs().get(tabId)!;
      store.handleStreamChunk({ chunk_type: 'Text', data: { content: 'Hello' } });
      store.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: `s-${tabId}` },
      } as never);
    }

    function sessionEvent(tab_id: string, kind: ChatSessionEventKind, project = 'test'): void {
      mockTauri.dispatchEvent(CHAT_SESSION_EVENT, { project, tab_id, kind });
    }

    function keepInView(ms = DWELL_MS): void {
      TestBed.tick();
      vi.advanceTimersByTime(ms);
      TestBed.tick();
    }

    it('marks a background tab with the event it raised, the latest one winning', async () => {
      const { background } = await twoTabs();
      window.dispatchEvent(new Event('focus'));

      sessionEvent(background, 'turn_finished');
      TestBed.tick();
      expect(service.tabs().get(background)?.unseenEvent()).toBe('turn_finished');

      sessionEvent(background, 'session_error');
      TestBed.tick();
      expect(service.tabs().get(background)?.unseenEvent()).toBe('session_error');
    });

    it('leaves the active tab unmarked while the chat view shows it in a focused window', async () => {
      const { active } = await twoTabs();
      window.dispatchEvent(new Event('focus'));

      sessionEvent(active, 'awaiting_input');
      TestBed.tick();

      expect(service.activeStore().unseenEvent()).toBeNull();
    });

    it('marks the active tab while the chat view is closed, and keeps the mark there', async () => {
      const { active } = await twoTabs();
      window.dispatchEvent(new Event('focus'));
      service.setChatViewOpen(false);

      sessionEvent(active, 'turn_finished');
      keepInView();

      expect(service.activeStore().unseenEvent()).toBe('turn_finished');
    });

    it('clears the mark of the active tab once the regained window keeps it in view', async () => {
      const { active } = await twoTabs();
      window.dispatchEvent(new Event('blur'));
      sessionEvent(active, 'turn_finished');
      TestBed.tick();
      expect(service.activeStore().unseenEvent()).toBe('turn_finished');

      window.dispatchEvent(new Event('focus'));
      keepInView(DWELL_MS - 1);
      expect(service.activeStore().unseenEvent()).toBe('turn_finished');

      keepInView(1);
      expect(service.activeStore().unseenEvent()).toBeNull();
    });

    it('clears a mark once its tab is activated in a focused window, and only then', async () => {
      const { background } = await twoTabs();
      window.dispatchEvent(new Event('blur'));
      sessionEvent(background, 'awaiting_input');

      service.activateTab(background);
      keepInView();
      expect(service.tabs().get(background)?.unseenEvent()).toBe('awaiting_input');

      window.dispatchEvent(new Event('focus'));
      keepInView();
      expect(service.tabs().get(background)?.unseenEvent()).toBeNull();
    });

    it('keeps the mark of a tab the user leaves before the mark clears', async () => {
      const { background, active } = await twoTabs();
      window.dispatchEvent(new Event('blur'));
      sessionEvent(active, 'turn_finished');
      TestBed.tick();

      window.dispatchEvent(new Event('focus'));
      keepInView(DWELL_MS / 2);
      service.activateTab(background);
      keepInView();

      expect(service.tabs().get(active)?.unseenEvent()).toBe('turn_finished');
    });

    it('gives no mark to a tab that never held a conversation', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();
      const empty = service.activeTabId();
      await service.openTab();

      sessionEvent(empty, 'session_error');
      TestBed.tick();

      expect(service.tabs().get(empty)?.unseenEvent()).toBeNull();
    });

    it('ignores an event of another project and one for a closed tab', async () => {
      const { background } = await twoTabs();

      sessionEvent(background, 'turn_finished', 'other');
      sessionEvent('closed-tab', 'turn_finished');
      TestBed.tick();

      for (const store of service.tabs().values()) {
        expect(store.unseenEvent()).toBeNull();
      }
    });
  });

  describe('session title events', () => {
    async function twoTabs(): Promise<{ first: string; second: string }> {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();
      const first = service.activeTabId();
      const second = await service.openTab();
      for (const tabId of [first, second]) {
        service
          .tabs()
          .get(tabId)!
          .handleStreamChunk({
            chunk_type: 'SystemInit',
            data: { model: 'claude-opus-5-5', session_id: `s-${tabId}` },
          } as never);
      }
      return { first, second };
    }

    function titleEvent(
      tab_id: string,
      session_id: string,
      title: string | null,
      project = 'test'
    ): void {
      mockTauri.dispatchEvent(CHAT_TITLE_CHANGED_EVENT, { project, tab_id, session_id, title });
    }

    it('gives the title to the tab it names and exposes it for the history list', async () => {
      const { first, second } = await twoTabs();

      titleEvent(first, `s-${first}`, 'Auth login fix');
      TestBed.tick();

      expect(service.tabs().get(first)?.title()).toBe('Auth login fix');
      expect(service.tabs().get(second)?.title()).toBeNull();
      expect(service.lastTitleChange()).toEqual({
        project: 'test',
        tab_id: first,
        session_id: `s-${first}`,
        title: 'Auth login fix',
      });
    });

    it('ignores a title of another project and keeps the one for a closed tab out of every store', async () => {
      const { first } = await twoTabs();

      titleEvent(first, `s-${first}`, 'Inna rozmowa', 'other');
      titleEvent('closed-tab', 's-closed', 'Zamknięta');
      TestBed.tick();

      for (const store of service.tabs().values()) {
        expect(store.title()).toBeNull();
      }
      expect(service.lastTitleChange()?.title).toBe('Zamknięta');
    });
  });

  describe('tabsByRecentUse', () => {
    it('lists the most recently active tab first and drops closed tabs', async () => {
      await service.init();
      const first = service.activeTabId();
      const second = await service.openTab();
      const third = await service.openTab();
      expect(service.tabsByRecentUse()).toEqual([third, second, first]);

      service.activateTab(first);
      expect(service.tabsByRecentUse()).toEqual([first, third, second]);

      await service.requestCloseTab(third);
      expect(service.tabsByRecentUse()).toEqual([first, second]);
    });

    it('lists a tab that was never active after the others', async () => {
      await service.init();
      const first = service.activeTabId();

      const opening = service.openTab();
      const [, added] = Array.from(service.tabs().keys());
      expect(service.tabsByRecentUse()).toEqual([first, added]);

      await opening;
      expect(service.tabsByRecentUse()).toEqual([added, first]);
    });

    it('starts over with the one fresh tab after a project switch', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();
      await service.openTab();

      mockTauri.dispatchEvent('project_switch_started', { project: 'test' });

      expect(service.tabsByRecentUse()).toEqual([service.activeTabId()]);
    });
  });

  describe('pendingModelOverride — project switch clears queued pick', () => {
    it('a project switch clears a queued mid-stream pick so a later SystemInit sends no /model', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      service.handleStreamChunk({
        chunk_type: 'SystemInit',
        data: { model: 'claude-opus-4-8', session_id: 'sess-live' },
      });
      await Promise.resolve();
      service.isStreaming = true;
      await service.applyModelSelection({
        catalogId: 'claude-opus-4-8-1m',
        wireId: 'claude-opus-4-8[1m]',
        providerId: 'anthropic',
        kind: 'anthropic_oauth',
        isDefault: false,
        contextTokens: null,
      });
      expect(service.pendingModelOverride()).toBe('claude-opus-4-8[1m]');
      service.isStreaming = false;

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
      await new Promise((r) => setTimeout(r, 10));
      expect(service.pendingModelOverride()).toBeNull();

      service.handleStreamChunk({
        chunk_type: 'SystemInit',
        data: { model: 'claude-sonnet-5', session_id: 'sess-other' },
      });
      await Promise.resolve();

      const modelSendCall = invokeSpy.mock.calls.find(([cmd]) => cmd === 'switch_chat_model');
      expect(modelSendCall).toBeUndefined();
    });
  });

  describe('plan usage limits (get_usage) and the rate_limit_event signal', () => {
    const NOW = Date.parse('2026-09-18T10:00:00Z');
    const WARNING = {
      status: 'allowed_warning',
      rate_limit_type: 'five_hour',
      utilization_percent: 60,
      resets_at: 1738425600,
      overage_status: null,
      is_using_overage: false,
    };
    let usageCalls: number;

    function useProvider(kind: string): void {
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd, args) => {
        if (cmd === 'get_llm_config') {
          return {
            provider: kind.startsWith('anthropic') ? 'anthropic' : 'local',
            model: null,
            base_url: null,
            default_base_url: null,
            providers: [{ id: 'active', kind }],
            active: { provider_id: 'active' },
          };
        }
        if (cmd === 'get_plan_usage') {
          usageCalls += 1;
          return {
            subscription_type: 'max',
            rate_limits_available: true,
            rate_limits: {
              five_hour: { utilization: 15, resets_at: '2026-09-18T12:40:00.744446+00:00' },
              seven_day: { utilization: 70, resets_at: '2026-09-22T21:00:00.744471+00:00' },
              seven_day_opus: null,
              seven_day_sonnet: null,
              model_scoped: [],
              extra_usage: null,
            },
          };
        }
        return base(cmd, args);
      };
    }

    async function settle(): Promise<void> {
      for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
    }

    beforeEach(() => {
      usageCalls = 0;
      TestBed.inject(ProjectStateService).activeProject.set('test');
    });

    it('reads the limits as soon as the session answers initialize', async () => {
      useProvider('anthropic_oauth');

      mockTauri.dispatchEvent('chat_session_info', {
        project: 'test',
        status: { state: 'ready', info: { models: [], account: {} } },
      });
      TestBed.tick();
      await settle();

      expect(usageCalls).toBe(1);
      const windows = TestBed.inject(PlanUsageService).limits('test', NOW)?.windows ?? [];
      expect(windows.map((w) => [w.key, w.utilization])).toEqual([
        ['five_hour', 15],
        ['seven_day', 70],
      ]);
    });

    it('re-reads the limits after every completed turn', async () => {
      useProvider('anthropic_oauth');
      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'hi' } });

      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0.05 },
      });
      await settle();

      expect(usageCalls).toBe(1);
    });

    it('re-reads the limits after a turn that ended in an error', async () => {
      useProvider('anthropic_oauth');

      service.handleStreamChunk({ chunk_type: 'Error', data: { content: 'boom' } });
      await settle();

      expect(usageCalls).toBe(1);
    });

    it('stores a 60% warning as the status signal and triggers a refresh', async () => {
      useProvider('anthropic_oauth');

      service.handleStreamChunk({ chunk_type: 'RateLimit', data: WARNING });
      await settle();

      expect(TestBed.inject(PlanUsageService).lastSignal('test')).toEqual(WARNING);
      expect(usageCalls).toBe(1);
    });

    it('keeps the status and reset time of an event that carries no utilization', async () => {
      useProvider('anthropic_oauth');
      const allowed = { ...WARNING, status: 'allowed', utilization_percent: null };

      service.handleStreamChunk({ chunk_type: 'RateLimit', data: allowed });
      await settle();

      expect(TestBed.inject(PlanUsageService).lastSignal('test')).toEqual(allowed);
      expect(usageCalls).toBe(1);
    });

    it('keeps the limits across a new conversation', async () => {
      useProvider('anthropic_oauth');
      service.handleStreamChunk({ chunk_type: 'RateLimit', data: WARNING });
      await settle();

      service.resetForNewConversation();

      const planUsage = TestBed.inject(PlanUsageService);
      expect(planUsage.limits('test', NOW)?.windows.length).toBe(2);
      expect(planUsage.lastSignal('test')).toEqual(WARNING);
    });

    it('never asks for plan limits with an API key: there are none', async () => {
      useProvider('anthropic_api_key');

      service.handleStreamChunk({ chunk_type: 'RateLimit', data: WARNING });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0.05 },
      });
      await settle();

      expect(usageCalls).toBe(0);
      expect(TestBed.inject(PlanUsageService).limits('test', NOW)).toBeNull();
      expect(TestBed.inject(PlanUsageService).lastSignal('test')).toBeNull();
    });

    it('never sends a control request for a proxy-routed provider', async () => {
      useProvider('local');

      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0.05 },
      });
      await settle();

      expect(usageCalls).toBe(0);
    });

    it('drops the limits on logout', async () => {
      useProvider('anthropic_oauth');
      const projectState = TestBed.inject(ProjectStateService);
      await service.init();
      service.handleStreamChunk({ chunk_type: 'RateLimit', data: WARNING });
      await settle();
      expect(TestBed.inject(PlanUsageService).limits('test', NOW)).not.toBeNull();

      projectState.forceUnconfigured();

      expect(TestBed.inject(PlanUsageService).limits('test', NOW)).toBeNull();
      expect(TestBed.inject(PlanUsageService).lastSignal('test')).toBeNull();
    });

    it('drops the limits when the provider stops being an Anthropic sign-in', async () => {
      useProvider('anthropic_oauth');
      service.handleStreamChunk({ chunk_type: 'RateLimit', data: WARNING });
      await settle();
      expect(TestBed.inject(PlanUsageService).limits('test', NOW)).not.toBeNull();

      useProvider('local');
      await service.refreshLlmConfigCache();

      expect(TestBed.inject(PlanUsageService).limits('test', NOW)).toBeNull();
    });

    it('output tokens accumulate across turns', () => {
      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'hi' } });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: {
          session_id: 'abc',
          total_cost: 0.02,
          usage: { input_tokens: 3, output_tokens: 65 },
        },
      });
      expect(service.sessionStats?.total_output_tokens).toBe(65);

      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'bye' } });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: {
          session_id: 'abc',
          total_cost: 0.04,
          usage: { input_tokens: 3, output_tokens: 88 },
        },
      });
      expect(service.sessionStats?.total_output_tokens).toBe(153);
    });
  });

  describe('stopConversation', () => {
    it('stopConversation finalizes text blocks and resets isStreaming', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      service.isStreaming = true;
      service._setState({ currentBlocks: [{ type: 'text', content: 'partial' }] });
      await service.stopConversation();
      expect(invokeSpy).toHaveBeenCalledWith('stop_chat', { tabId: service.tabId });
      expect(invokeSpy).toHaveBeenCalledTimes(1);
      expect(service.isStreaming).toBe(false);
      expect(service.currentBlocks).toEqual([]);
      expect(service.messages).toHaveLength(1);
      expect(service.messages[0].role).toBe('assistant');
      expect(service.messages[0].blocks).toEqual([{ type: 'text', content: 'partial' }]);
    });

    it('stopConversation drops unanswered ask_user blocks when finalizing', async () => {
      service.isStreaming = true;
      service._setState({
        currentBlocks: [
          { type: 'text', content: 'Let me ask:' },
          {
            type: 'ask_user',
            question: {
              tool_id: 't1',
              questions: [{ question: 'q?', header: '', options: [], multi_select: false }],
              current_index: 0,
              answers: [null],
            },
          },
        ],
      });
      await service.stopConversation();
      expect(service.messages).toHaveLength(1);
      expect(service.messages[0].blocks).toEqual([{ type: 'text', content: 'Let me ask:' }]);
    });

    it('stopConversation skips appending an assistant message if only ask_user was pending', async () => {
      service.isStreaming = true;
      service._setState({
        currentBlocks: [
          {
            type: 'ask_user',
            question: {
              tool_id: 't1',
              questions: [{ question: 'q?', header: '', options: [], multi_select: false }],
              current_index: 0,
              answers: [null],
            },
          },
        ],
      });
      await service.stopConversation();
      expect(service.messages).toHaveLength(0);
      expect(service.isStreaming).toBe(false);
    });

    it('stopConversation called twice only invokes stop_chat once', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      service.isStreaming = true;
      const p1 = service.stopConversation();
      const p2 = service.stopConversation();
      await Promise.all([p1, p2]);
      expect(invokeSpy.mock.calls.filter((c) => c[0] === 'stop_chat')).toHaveLength(1);
    });

    it('stopConversation is a no-op when not streaming', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      service.isStreaming = false;
      await service.stopConversation();
      expect(invokeSpy).not.toHaveBeenCalled();
    });

    it('stopConversation resets state and surfaces a real backend failure to the user', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'stop_chat') throw new Error('ipc broken');
        return undefined;
      };
      service.isStreaming = true;
      service._setState({ currentBlocks: [{ type: 'text', content: 'x' }] });
      await service.stopConversation();
      expect(service.isStreaming).toBe(false);
      expect(service.messages).toHaveLength(2);
      const errorBlock = service.messages[1].blocks[0];
      expect(errorBlock.type).toBe('error');
      expect((errorBlock as { type: 'error'; content: string }).content).toContain('Stop failed');
    });

    it('stopConversation suppresses benign "no active session" without surfacing an error', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'stop_chat') throw new Error('no active session');
        return undefined;
      };
      service.isStreaming = true;
      service._setState({ currentBlocks: [{ type: 'text', content: 'x' }] });
      await service.stopConversation();
      expect(service.isStreaming).toBe(false);
      expect(service.messages).toHaveLength(1);
    });

    it('stopConversation increments _turnId so late stream chunks are dropped', async () => {
      service.isStreaming = true;
      const before = service.turnId;
      await service.stopConversation();
      expect(service.turnId).toBeGreaterThan(before);
    });

    it('stop_chat reuses the existing session — next sendMessage skips start_chat / resume_conversation', async () => {
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        return undefined;
      };

      service.isStreaming = true;
      service._setState({ currentBlocks: [{ type: 'text', content: 'partial' }] });
      await service.stopConversation();

      expect(calls).toContain('stop_chat');
      expect(calls).not.toContain('resume_conversation');
      expect(calls).not.toContain('start_chat');

      await service.sendMessage('next turn on same session');
      expect(calls.filter((c) => c === 'send_message')).toHaveLength(1);
    });

    it('QueueDrained after Result dispatches the queued turn (not-streaming gate must pass it)', async () => {
      mockTauri.isRunningInTauri = () => true;
      await service.init();
      service._setState({ pendingQueue: { text: 'queued follow-up', queued_at: 1 } });
      service.isStreaming = true;
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'Result',
        tab_id: service.tabId,
        data: {
          session_id: 's-q',
          total_cost: 0.01,
          usage: { output_tokens: 5 },
          result_text: null,
          context_window_size: 200_000,
        },
      });
      expect(service.isStreaming).toBe(false);

      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'QueueDrained',
        tab_id: service.tabId,
        data: { session_id: 's-q', text: 'queued follow-up' },
      });
      expect(service.pendingQueue).toBeNull();
      expect(service.isStreaming).toBe(true);
      const lastUser = [...service.messages].reverse().find((m) => m.role === 'user');
      expect(
        lastUser?.blocks.some((b) => b.type === 'text' && b.content === 'queued follow-up')
      ).toBe(true);

      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'Text',
        tab_id: service.tabId,
        data: { content: 'ACK' },
      });
      expect(service.currentBlocks.some((b) => b.type === 'text' && b.content === 'ACK')).toBe(
        true
      );
    });

    it('late content chunks arriving after stopConversation are dropped via _turnId guard', async () => {
      mockTauri.isRunningInTauri = () => true;
      await service.init();
      service.isStreaming = true;
      await service.stopConversation();
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'Text',
        tab_id: service.tabId,
        data: { content: 'late content from stopped turn' },
      });
      expect(service.isStreaming).toBe(false);
      expect(service.currentBlocks).toEqual([]);
      const lateText = service.messages.some((m) =>
        m.blocks.some((b) => b.type === 'text' && b.content === 'late content from stopped turn')
      );
      expect(lateText).toBe(false);
    });

    it('RateLimit chunk dispatched between turns still reaches the plan usage signal', async () => {
      mockTauri.isRunningInTauri = () => true;
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd, args) =>
        cmd === 'get_llm_config'
          ? {
              provider: 'anthropic',
              model: null,
              base_url: null,
              default_base_url: null,
              providers: [{ id: 'anthropic', kind: 'anthropic_oauth' }],
              active: { provider_id: 'anthropic' },
            }
          : base(cmd, args);
      TestBed.inject(ProjectStateService).activeProject.set('test');
      await service.init();
      await service.refreshLlmConfigCache();
      service.isStreaming = true;
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'Result',
        tab_id: service.tabId,
        data: {
          session_id: 's1',
          total_cost: 0.01,
          usage: { output_tokens: 10 },
          result_text: null,
          context_window_size: 200_000,
        },
      });
      expect(service.isStreaming).toBe(false);
      expect(service.sessionStats).not.toBeNull();
      const signal = {
        status: 'rejected',
        rate_limit_type: 'five_hour',
        utilization_percent: 100,
        resets_at: 1776513600,
        overage_status: 'rejected',
        is_using_overage: false,
      };
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'RateLimit',
        tab_id: service.tabId,
        data: signal,
      });
      await new Promise((r) => setTimeout(r, 0));

      expect(TestBed.inject(PlanUsageService).lastSignal('test')).toEqual(signal);
    });

    it('SystemInit chunk dispatched between turns updates the model', async () => {
      mockTauri.isRunningInTauri = () => true;
      await service.init();
      expect(service.isStreaming).toBe(false);
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'SystemInit',
        tab_id: service.tabId,
        data: { model: 'claude-opus-4-7' },
      });
      service.isStreaming = true;
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'Result',
        tab_id: service.tabId,
        data: {
          session_id: 's2',
          total_cost: 0,
          usage: null,
          result_text: null,
          context_window_size: 200_000,
        },
      });
      expect(service.sessionStats?.model).toBe('claude-opus-4-7');
    });

    it('drops late Text chunks after stopConversation — _messages and _sessionStats unchanged', async () => {
      mockTauri.isRunningInTauri = () => true;
      await service.init();
      service.isStreaming = true;
      service._setState({ currentBlocks: [{ type: 'text', content: 'first' }] });
      await service.stopConversation();
      const messagesBefore = service.messages;
      const statsBefore = service.sessionStats;
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'Text',
        tab_id: service.tabId,
        data: { content: 'LATE' },
      });
      expect(service.messages).toBe(messagesBefore);
      expect(service.sessionStats).toBe(statsBefore);
      expect(service.currentBlocks).toEqual([]);
      expect(service.isStreaming).toBe(false);
    });

    it('drops late Result chunks after stopConversation — _messages length and _sessionStats identity unchanged', async () => {
      mockTauri.isRunningInTauri = () => true;
      await service.init();
      service.isStreaming = true;
      await service.stopConversation();
      const lengthBefore = service.messages.length;
      const statsBefore = service.sessionStats;
      mockTauri.dispatchEvent('chat_stream', {
        chunk_type: 'Result',
        tab_id: service.tabId,
        data: {
          session_id: 'late',
          total_cost: 99,
          usage: null,
          result_text: 'late',
          context_window_size: 200_000,
        },
      });
      expect(service.messages.length).toBe(lengthBefore);
      expect(service.sessionStats).toBe(statsBefore);
      expect(service.isStreaming).toBe(false);
    });

    it('submitAnswer: stopConversation wins the race, no error block is appended', async () => {
      mockTauri.isRunningInTauri = () => true;
      await service.init();
      service.isStreaming = true;
      service._setState({
        currentBlocks: [
          {
            type: 'ask_user',
            question: {
              tool_id: 't1',
              questions: [
                {
                  question: 'q?',
                  header: '',
                  options: [{ value: 'a', label: 'A' }],
                  multi_select: false,
                },
              ],
              current_index: 0,
              answers: [null],
            },
          },
        ],
      });
      const pendingAnswer = createDeferred<undefined>();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'submit_question_answer') return pendingAnswer.promise;
        return undefined;
      };
      const answerPromise = service.submitAnswer('t1', 0, 'A');
      await service.stopConversation();
      pendingAnswer.reject(new Error('Broken pipe'));
      await answerPromise;
      expect(service.messages.every((m) => m.blocks.every((b) => b.type !== 'error'))).toBe(true);
      expect(service.currentBlocks).toEqual([]);
    });
  });

  describe('a turn Claude Code started on its own', () => {
    const dispatch = (chunk_type: string, data: Record<string, unknown>): void =>
      mockTauri.dispatchEvent('chat_stream', { chunk_type, tab_id: service.tabId, data });

    beforeEach(async () => {
      mockTauri.isRunningInTauri = () => true;
      await service.init();
    });

    it('shows a task-notification turn with its origin row, thinking, tool and answer', () => {
      dispatch('SystemInit', { model: 'claude-opus-5-5', session_id: 's-1' });
      dispatch('TurnStarted', { origin: 'task_notification' });
      expect(service.isStreaming).toBe(true);
      dispatch('Thinking', { content: 'the tests finished' });
      dispatch('ToolStart', { tool_id: 't1', tool_name: 'Bash' });
      dispatch('ToolResult', { tool_id: 't1', content: 'ok', is_error: false });
      dispatch('Text', { content: 'All tests pass.' });
      dispatch('Result', { session_id: 's-1', result_text: 'All tests pass.' });

      expect(service.isStreaming).toBe(false);
      expect(service.messages).toHaveLength(2);
      expect(service.messages[0].role).toBe('user');
      expect(service.messages[0].blocks).toEqual([
        { type: 'turn_origin', origin: 'task_notification' },
      ]);
      expect(service.messages[1].role).toBe('assistant');
      expect(service.messages[1].blocks.map((b) => b.type)).toEqual([
        'thinking',
        'tool_use',
        'text',
      ]);
    });

    it('shows a scheduled turn with its origin row', () => {
      dispatch('TurnStarted', { origin: 'scheduled' });
      dispatch('Text', { content: 'Reminder: stand-up.' });
      dispatch('Result', { session_id: 's-1' });
      expect(service.messages.map((m) => m.blocks[0])).toEqual([
        { type: 'turn_origin', origin: 'scheduled' },
        { type: 'text', content: 'Reminder: stand-up.' },
      ]);
    });

    it('a composer turn is unchanged: no origin row, one user message', async () => {
      await service.sendMessage('hello');
      dispatch('SystemInit', { model: 'claude-opus-5-5', session_id: 's-1' });
      dispatch('TurnStarted', { origin: 'user' });
      dispatch('Text', { content: 'hi' });
      dispatch('Result', { session_id: 's-1' });
      expect(service.messages.map((m) => m.role)).toEqual(['user', 'assistant']);
      expect(service.messages[0].blocks).toEqual([{ type: 'text', content: 'hello' }]);
    });

    it('an origin arriving while a turn streams adds no row', () => {
      service.isStreaming = true;
      dispatch('TurnStarted', { origin: 'task_notification' });
      expect(service.messages).toHaveLength(0);
      expect(service.isStreaming).toBe(true);
    });

    it('chunks left over after Stop are still dropped', async () => {
      service.isStreaming = true;
      await service.stopConversation();
      dispatch('TurnStarted', { origin: 'user' });
      dispatch('Text', { content: 'late content from stopped turn' });
      dispatch('Result', { session_id: 's-1' });
      expect(service.isStreaming).toBe(false);
      expect(service.messages).toHaveLength(0);
    });

    it('a self-started turn can be stopped like any other', async () => {
      dispatch('TurnStarted', { origin: 'scheduled' });
      dispatch('Text', { content: 'partial' });
      await service.stopConversation();
      dispatch('Text', { content: 'after stop' });
      expect(service.isStreaming).toBe(false);
      expect(service.messages.map((m) => m.blocks)).toEqual([
        [{ type: 'turn_origin', origin: 'scheduled' }],
        [{ type: 'text', content: 'partial' }],
      ]);
    });
  });

  describe('context usage from get_context_usage (Anthropic)', () => {
    const SNAPSHOT_1M = {
      model: 'claude-opus-5[1m]',
      total_tokens: 46_567,
      max_tokens: 1_000_000,
      percentage: 5,
      categories: [{ name: 'System prompt', tokens: 3_902 }],
    };
    const SNAPSHOT_HAIKU = {
      model: 'claude-haiku-4-5',
      total_tokens: 62_767,
      max_tokens: 200_000,
      percentage: 31,
      categories: [{ name: 'System prompt', tokens: 8_257 }],
    };
    let snapshot: unknown;
    let contextCalls: number;

    function useKind(kind: string): void {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_llm_config') {
          return {
            provider: kind === 'local' ? 'local' : 'anthropic',
            model: null,
            base_url: null,
            default_base_url: null,
            providers: [{ id: 'active', kind }],
            active: { provider_id: 'active' },
          };
        }
        if (cmd === 'get_context_usage') {
          contextCalls += 1;
          if (snapshot instanceof Error) throw snapshot;
          return snapshot;
        }
        return undefined;
      };
    }

    async function settle(): Promise<void> {
      for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
    }

    function sessionReady(): void {
      mockTauri.dispatchEvent('chat_session_info', {
        project: 'test',
        status: { state: 'ready', info: { models: [], account: {} } },
      });
      TestBed.tick();
    }

    beforeEach(() => {
      snapshot = SNAPSHOT_1M;
      contextCalls = 0;
      TestBed.inject(ProjectStateService).activeProject.set('test');
    });

    it('shows used and max before the first turn of a fresh session', async () => {
      useKind('anthropic_oauth');

      sessionReady();
      await settle();

      expect(service.sessionStats?.context).toEqual(SNAPSHOT_1M);
      expect(service.sessionStats?.context_window_size).toBe(1_000_000);
      expect(service.sessionStats?.session_id).toBe('');
    });

    it('also serves an API-key session: the context is not a plan limit', async () => {
      useKind('anthropic_api_key');

      sessionReady();
      await settle();

      expect(service.sessionStats?.context_window_size).toBe(1_000_000);
    });

    it('keeps the seeded window when SystemInit later brings the session id', async () => {
      useKind('anthropic_oauth');
      sessionReady();
      await settle();

      service.handleStreamChunk({
        chunk_type: 'SystemInit',
        data: { model: 'claude-opus-5[1m]', session_id: 'sess-1' },
      });

      expect(service.sessionStats?.session_id).toBe('sess-1');
      expect(service.sessionStats?.context).toEqual(SNAPSHOT_1M);
      expect(service.sessionStats?.context_window_size).toBe(1_000_000);
    });

    it('re-reads the context after every completed turn and keeps it in the new stats', async () => {
      useKind('anthropic_oauth');
      await service.refreshLlmConfigCache();
      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'hi' } });

      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0.05, context_window_size: 1_000_000 },
      });
      await settle();

      expect(contextCalls).toBe(1);
      expect(service.sessionStats?.context).toEqual(SNAPSHOT_1M);
      expect(service.sessionStats?.session_id).toBe('abc');
    });

    it('after a switch from a 1M model to Haiku the window is 200k before the next turn ends', async () => {
      useKind('anthropic_oauth');
      sessionReady();
      await settle();
      expect(service.sessionStats?.context_window_size).toBe(1_000_000);

      service.handleStreamChunk({
        chunk_type: 'ControlChip',
        data: { command: 'model', argument: 'claude-haiku-4-5' },
      });
      expect(service.sessionStats?.context_window_size).toBeNull();
      expect(service.sessionStats?.context).toBeUndefined();

      snapshot = SNAPSHOT_HAIKU;
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0 },
      });
      await settle();

      expect(service.sessionStats?.context_window_size).toBe(200_000);
      expect(service.sessionStats?.context?.total_tokens).toBe(62_767);
    });

    it('an effort chip leaves the window alone', async () => {
      useKind('anthropic_oauth');
      sessionReady();
      await settle();

      service.handleStreamChunk({
        chunk_type: 'ControlChip',
        data: { command: 'effort', argument: 'high' },
      });

      expect(service.sessionStats?.context_window_size).toBe(1_000_000);
    });

    it('with get_context_usage failing the window comes from the result, and none is shown before it', async () => {
      useKind('anthropic_oauth');
      snapshot = new Error("control request 'get_context_usage' got no response within 5000 ms");

      sessionReady();
      await settle();
      expect(service.sessionStats).toBeNull();

      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'hi' } });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0, context_window_size: 1_000_000 },
      });
      await settle();

      expect(service.sessionStats?.context_window_size).toBe(1_000_000);
      expect(service.sessionStats?.context).toBeUndefined();
    });

    it('drops a stale snapshot when a later read fails, so the result stream feeds the meter', async () => {
      useKind('anthropic_oauth');
      sessionReady();
      await settle();
      expect(service.sessionStats?.context).toEqual(SNAPSHOT_1M);

      snapshot = new Error('chat session is busy');
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0, context_window_size: 1_000_000 },
      });
      await settle();

      expect(service.sessionStats?.context).toBeUndefined();
      expect(service.sessionStats?.context_window_size).toBe(1_000_000);
    });

    it('ignores an answer that arrives after a new conversation started', async () => {
      useKind('anthropic_oauth');
      await service.refreshLlmConfigCache();
      let release!: (v: unknown) => void;
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd, args) =>
        cmd === 'get_context_usage' ? new Promise((r) => (release = r)) : base(cmd, args);

      sessionReady();
      await settle();
      service.resetForNewConversation();
      release(SNAPSHOT_1M);
      await settle();

      expect(service.sessionStats).toBeNull();
    });

    it('a proxy-routed provider never asks Claude Code for its context', async () => {
      useKind('open_router');
      await service.refreshLlmConfigCache();

      sessionReady();
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0 },
      });
      await settle();

      expect(contextCalls).toBe(0);
      expect(service.sessionStats?.context_window_size).toBe(DEFAULT_CONTEXT_TOKENS);
    });

    it('a model chip on a routed provider keeps the window it had', async () => {
      useKind('open_router');
      await service.refreshLlmConfigCache();
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0, context_window_size: 128_000 },
      });

      service.handleStreamChunk({
        chunk_type: 'ControlChip',
        data: { command: 'model', argument: 'openrouter/x-ai/grok-4.3' },
      });

      expect(service.sessionStats?.context_window_size).toBe(128_000);
    });
  });

  describe('resume on restart', () => {
    type RestartInternal = {
      notifyRestartBegin(): Promise<void>;
      notifyReady(): void;
    };
    type TokensInternal = {
      _lastContextTokens: number | null;
      _persistedContextTokens: number | null;
    };

    async function fireRestart(projectState: ProjectStateService): Promise<void> {
      await (projectState as unknown as RestartInternal).notifyRestartBegin();
      projectState.notifyRestartComplete();
      await new Promise((r) => setTimeout(r, 0));
    }

    let projectState: ProjectStateService;

    beforeEach(async () => {
      projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();
    });

    it('resumes a turn the begin hook interrupted when the apply left claude alone', async () => {
      service.seedSessionId('sess-1');
      service.isStreaming = true;
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'apply_pending_changes') return { status: 'stale', applied: [], note: null };
        if (cmd === 'get_conversation') return { session_id: 'sess-1', messages: [] };
        return undefined;
      };

      await projectState.applyChanges('test', 'old-plan', true);
      await vi.waitFor(() => expect(calls).toContain('resume_conversation'));

      expect(calls.indexOf('stop_chat')).toBeLessThan(calls.indexOf('resume_conversation'));
    });

    it('does not touch the chat for an apply that does not recreate claude', async () => {
      service.seedSessionId('sess-1');
      service.isStreaming = true;
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'apply_pending_changes') {
          return { status: 'applied', applied: ['proxy'], note: null };
        }
        return undefined;
      };

      await projectState.applyChanges('test', 'plan', false);
      await new Promise((r) => setTimeout(r, 0));

      expect(calls).not.toContain('stop_chat');
      expect(calls).not.toContain('resume_conversation');
    });

    it('resumes the durable session with NO ChatComponent mounted (key regression)', async () => {
      service.seedSessionId('sess-1');
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_conversation') {
          return {
            session_id: 'sess-1',
            messages: [{ role: 'user', blocks: [{ type: 'text', content: 'restored' }] }],
          };
        }
        return undefined;
      };

      await fireRestart(projectState);

      expect(calls).toContain('resume_conversation');
      expect(service.messagesFromState()[0]?.blocks[0]).toEqual({
        type: 'text',
        content: 'restored',
      });
    });

    it('seeds the ctx meter from the transcript last per-call usage on resume', async () => {
      service.seedSessionId('sess-seed');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_conversation') {
          return {
            session_id: 'sess-seed',
            messages: [
              { role: 'user', content: 'q' },
              {
                role: 'assistant',
                content: 'a1',
                usage: {
                  input_tokens: 5,
                  output_tokens: 9,
                  cache_read_tokens: 30_000,
                  cache_write_tokens: 100,
                },
              },
              {
                role: 'assistant',
                content: 'a2',
                usage: {
                  input_tokens: 2,
                  output_tokens: 1660,
                  cache_read_tokens: 66_844,
                  cache_write_tokens: 4920,
                },
              },
              { role: 'assistant', content: 'subagent output' },
            ],
          };
        }
        return undefined;
      };

      await fireRestart(projectState);

      expect(service.sessionStats?.context_usage?.cache_read_tokens).toBe(66_844);
      expect(service.lastContextTokens).toBe(71_766);
    });

    it('skips a trailing all-zero usage (aborted/errored call) and seeds from the prior real call', async () => {
      service.seedSessionId('sess-seed-zero');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_conversation') {
          return {
            session_id: 'sess-seed-zero',
            messages: [
              { role: 'user', content: 'q' },
              {
                role: 'assistant',
                content: 'a1',
                usage: {
                  input_tokens: 5,
                  output_tokens: 9,
                  cache_read_tokens: 30_000,
                  cache_write_tokens: 100,
                },
              },
              {
                role: 'assistant',
                content: 'a2',
                usage: {
                  input_tokens: 0,
                  output_tokens: 0,
                  cache_read_tokens: 0,
                  cache_write_tokens: 0,
                },
              },
            ],
          };
        }
        return undefined;
      };

      await fireRestart(projectState);

      expect(service.sessionStats?.context_usage?.cache_read_tokens).toBe(30_000);
      expect(service.lastContextTokens).toBe(30_105);
    });

    it('does not seed context when every assistant usage in the transcript is all-zero', async () => {
      service.seedSessionId('sess-seed-all-zero');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_conversation') {
          return {
            session_id: 'sess-seed-all-zero',
            messages: [
              { role: 'user', content: 'q' },
              {
                role: 'assistant',
                content: 'a1',
                usage: {
                  input_tokens: 0,
                  output_tokens: 0,
                  cache_read_tokens: 0,
                  cache_write_tokens: 0,
                },
              },
            ],
          };
        }
        return undefined;
      };

      await fireRestart(projectState);

      expect(service.sessionStats?.context_usage).toBeUndefined();
      expect(service.lastContextTokens).toBeNull();
    });

    it('auto-resumes when unmounted even if history does not fit the target window', async () => {
      service.seedSessionId('sess-2');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_conversation') return { session_id: 'sess-2', messages: [] };
        return undefined;
      };

      await fireRestart(projectState);

      expect(calls).toContain('resume_conversation');
    });

    it('starts a fresh session (not resume) when a decider returns "fresh" and history does not fit', async () => {
      projectState.status.set('ready');
      service.seedSessionId('sess-3');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      service.setResumeDecider(() => Promise.resolve('fresh'));
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        return undefined;
      };

      await fireRestart(projectState);

      expect(calls).not.toContain('resume_conversation');
      expect(calls).toContain('start_chat');
      expect(service.lastKnownSessionId).toBeNull();
    });

    it('resumes when the decider returns "resume" and history does not fit', async () => {
      service.seedSessionId('sess-4');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      service.setResumeDecider(() => Promise.resolve('resume'));
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_conversation') return { session_id: 'sess-4', messages: [] };
        return undefined;
      };

      await fireRestart(projectState);

      expect(calls).toContain('resume_conversation');
    });

    it('drops a decider answer once the chat moved to another session while the dialog was open', async () => {
      service.seedSessionId('sess-asked');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      const answer = createDeferred<'resume' | 'fresh'>();
      service.setResumeDecider(() => answer.promise);
      const resumed: unknown[] = [];
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'resume_conversation') resumed.push(args?.['sessionId']);
        return undefined;
      };

      await fireRestart(projectState);
      await service.activeStore().resumeConversation('sess-chosen');
      answer.resolve('resume');
      await new Promise((r) => setTimeout(r, 0));

      expect(resumed).toEqual(['sess-chosen']);
      expect(service.lastKnownSessionId).toBe('sess-chosen');
    });

    it('re-reads the llm config so a GROWN post-restart window auto-resumes without asking', async () => {
      service.seedSessionId('sess-window');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      const decider = vi.fn(() => Promise.resolve('fresh' as const));
      service.setResumeDecider(decider);
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_llm_config') return { provider: 'anthropic', context_tokens: 200_000 };
        if (cmd === 'get_conversation') return { session_id: 'sess-window', messages: [] };
        return undefined;
      };

      await fireRestart(projectState);

      expect(decider).not.toHaveBeenCalled();
      expect(calls).toContain('resume_conversation');
    });

    it('re-reads the llm config so a SHRUNK post-restart window asks instead of blind-resuming', async () => {
      service.seedSessionId('sess-shrunk');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 200_000;
      const decider = vi.fn(() => Promise.resolve('resume' as const));
      service.setResumeDecider(decider);
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_llm_config') return { provider: 'local', context_tokens: 8192 };
        if (cmd === 'get_conversation') return { session_id: 'sess-shrunk', messages: [] };
        return undefined;
      };

      await fireRestart(projectState);

      expect(decider).toHaveBeenCalledTimes(1);
      expect(calls).toContain('resume_conversation');
    });

    it('resumes without asking when the target model has no known context window', async () => {
      service.seedSessionId('sess-unknown-window');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 200_000;
      const decider = vi.fn(() => Promise.resolve('fresh' as const));
      service.setResumeDecider(decider);
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_llm_config') return { provider: 'local', context_tokens: null };
        if (cmd === 'get_conversation') return { session_id: 'sess-unknown-window', messages: [] };
        return undefined;
      };

      await fireRestart(projectState);

      expect(decider).not.toHaveBeenCalled();
      expect(calls).toContain('resume_conversation');
      expect(calls).not.toContain('start_chat');
      expect(mockLogger.info).toHaveBeenCalledWith(
        '[chat-state] restart resume decision: history_tokens=25229 window_tokens=unknown fits=true decider=true'
      );
    });

    it('keeps a session awaited from the end of a restart until its resume ends, the resume-or-fresh dialog included', async () => {
      service.seedSessionId('sess-awaited');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      const config = createDeferred<unknown>();
      const answer = createDeferred<'resume' | 'fresh'>();
      const resumed = createDeferred<void>();
      const decider = vi.fn(() => answer.promise);
      service.setResumeDecider(decider);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_llm_config') return config.promise;
        if (cmd === 'resume_conversation') return resumed.promise;
        if (cmd === 'get_conversation') return { session_id: 'sess-awaited', messages: [] };
        return undefined;
      };
      expect(projectState.restarting).toBe(false);
      expect(service.sessionAwaitedFromState()).toBe(false);

      projectState.notifyRestartComplete();
      expect(service.sessionAwaitedFromState()).toBe(true);
      config.resolve({ provider: 'anthropic', context_tokens: 8192 });
      await vi.waitFor(() => expect(decider).toHaveBeenCalledTimes(1));
      expect(service.sessionAwaitedFromState()).toBe(true);
      answer.resolve('resume');
      await new Promise((r) => setTimeout(r, 0));
      expect(service.sessionAwaitedFromState()).toBe(true);

      resumed.resolve();
      await vi.waitFor(() => expect(service.sessionAwaitedFromState()).toBe(false));
    });

    it('logs the restart resume decision when a known window is too small and the decider is asked', async () => {
      service.seedSessionId('sess-log-ask');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      service.setResumeDecider(() => Promise.resolve('resume'));
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_conversation') return { session_id: 'sess-log-ask', messages: [] };
        return undefined;
      };

      await fireRestart(projectState);

      expect(mockLogger.info).toHaveBeenCalledWith(
        '[chat-state] restart resume decision: history_tokens=25229 window_tokens=8192 fits=false decider=true'
      );
    });

    it('does nothing on restart when no durable session id is known', async () => {
      service.clearSessionTracking();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        return undefined;
      };

      await fireRestart(projectState);

      expect(calls).not.toContain('resume_conversation');
    });

    it('does not resume on a bare ready (project switch, no restart-complete)', async () => {
      service.seedSessionId('sess-5');
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        return undefined;
      };

      (projectState as unknown as RestartInternal).notifyReady();
      await new Promise((r) => setTimeout(r, 0));

      expect(calls).not.toContain('resume_conversation');
    });

    it('clears the durable id on a project switch (switching) so it cannot resume later', async () => {
      service.seedSessionId('sess-6');
      expect(service.lastKnownSessionId).toBe('sess-6');

      mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
      await new Promise((r) => setTimeout(r, 10));

      expect(service.lastKnownSessionId).toBeNull();
    });

    it('keeps the resume decider registered across a project switch (the store behind it is discarded)', async () => {
      const decider = vi.fn(() => Promise.resolve('fresh' as const));
      service.setResumeDecider(decider);
      const storeBeforeSwitch = service.activeStore();

      mockTauri.dispatchEvent('project_switch_started', { project: 'other-project' });
      await new Promise((r) => setTimeout(r, 10));

      expect(service.activeStore()).not.toBe(storeBeforeSwitch);
      projectState.status.set('ready');

      service.seedSessionId('sess-after-switch');
      (service.activeStore() as unknown as TokensInternal)._lastContextTokens = 25229;
      (service.activeStore() as unknown as TokensInternal)._persistedContextTokens = 8192;
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        return undefined;
      };

      await fireRestart(projectState);

      expect(decider).toHaveBeenCalledTimes(1);
      expect(calls).toContain('start_chat');
      expect(calls).not.toContain('resume_conversation');
    });

    it('interrupts a streaming turn on restart-begin', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      service.isStreaming = true;
      await (projectState as unknown as RestartInternal).notifyRestartBegin();
      expect(invokeSpy).toHaveBeenCalledWith('stop_chat', { tabId: service.tabId });
      expect(service.isStreaming).toBe(false);
    });

    it('does not interrupt on restart-begin when not streaming', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      service.isStreaming = false;
      await (projectState as unknown as RestartInternal).notifyRestartBegin();
      expect(invokeSpy.mock.calls.map(([cmd]) => cmd)).not.toContain('stop_chat');
    });

    it('adopts a changed session_id from a post-resume Result (fork guard)', () => {
      service.seedSessionId('old');
      service.handleStreamChunk({ chunk_type: 'Text', data: { content: 'a' } });
      service.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'new', total_cost: 0 },
      });
      expect(service.lastKnownSessionId).toBe('new');
    });

    it('a remount init() mid-resume does not start a competing start_chat', async () => {
      projectState.status.set('ready');
      service.seedSessionId('sess-mid');
      const pendingResume = createDeferred();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_conversation') {
          return {
            session_id: 'sess-mid',
            messages: [{ role: 'user', blocks: [{ type: 'text', content: 'restored' }] }],
          };
        }
        if (cmd === 'resume_conversation') await pendingResume.promise;
        return undefined;
      };

      const restartDone = fireRestart(projectState);
      await vi.waitFor(() => {
        expect(calls).toContain('resume_conversation');
      });
      await service.init();
      pendingResume.resolve();
      await restartDone;

      await vi.waitFor(() => {
        expect(service.messagesFromState()[0]?.blocks[0]).toEqual({
          type: 'text',
          content: 'restored',
        });
      });
      expect(calls).not.toContain('start_chat');
    });

    it('a remount init() just after resume completes still does not start_chat', async () => {
      projectState.status.set('ready');
      service.seedSessionId('sess-done');
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'get_conversation') return { session_id: 'sess-done', messages: [] };
        return undefined;
      };

      await fireRestart(projectState);
      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      expect(calls).not.toContain('start_chat');
      expect(service.lastKnownSessionId).toBe('sess-done');
    });

    it('newConversation reset then init() still starts a fresh session', async () => {
      projectState.status.set('ready');
      service.resetForNewConversation();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        return undefined;
      };

      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      expect(calls).toContain('start_chat');
    });
  });

  describe('stale in-flight session flows across a project switch', () => {
    let projectState: ProjectStateService;

    beforeEach(async () => {
      projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      projectState.status.set('ready');
      await service.init();
      await new Promise((r) => setTimeout(r, 0));
    });

    async function switchProjectMidFlight(): Promise<void> {
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      await new Promise((r) => setTimeout(r, 10));
    }

    it('a stale session start failing after a completed switch leaves the project status alone and the fresh store starts', async () => {
      const startGate = createDeferred<void>();
      const startTabs: unknown[] = [];
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'start_chat') {
          startTabs.push(args?.['tabId']);
          return startTabs.length === 1 ? startGate.promise : undefined;
        }
        if (cmd === 'get_pending_changes') return SETTLED_PENDING_CHANGES;
        if (cmd === 'list_projects')
          return { projects: [{ name: 'other', dir: '/tmp/other' }], active_project: 'other' };
        if (cmd === 'get_auth_status')
          return {
            api_key_configured: false,
            oauth_authenticated: true,
            needs_anthropic_auth: true,
            provider_configured: true,
          };
        return undefined;
      };
      const staleStore = service.activeStore();
      const stale = staleStore.startChatSession();
      await new Promise((r) => setTimeout(r, 0));

      await switchProjectMidFlight();
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other' });
      await new Promise((r) => setTimeout(r, 10));
      expect(projectState.status()).toBe('ready');
      expect(startTabs[1]).toBe(service.activeStore().tabId);

      startGate.reject(new Error('session spawn failed'));
      await expect(stale).resolves.toBe('skipped');
      expect(projectState.status()).toBe('ready');
      expect(projectState.error).toBe('');
    });

    it('a stale resume rejected as unauthenticated after a switch does not run retryAuth', async () => {
      const resumeGate = createDeferred<void>();
      const retryAuthSpy = vi.spyOn(projectState, 'retryAuth').mockResolvedValue(undefined);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'resume_conversation') return resumeGate.promise;
        if (cmd === 'get_conversation') return { session_id: 'sess-stale', messages: [] };
        return undefined;
      };
      const staleStore = service.activeStore();
      const stale = staleStore.resumeConversation('sess-stale');
      await new Promise((r) => setTimeout(r, 0));

      await switchProjectMidFlight();
      resumeGate.reject(new Error('not authenticated'));
      await stale;

      expect(retryAuthSpy).not.toHaveBeenCalled();
      expect(projectState.status()).toBe('switching');
    });

    it('resumeConversation on a disposed store is a no-op', async () => {
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        return undefined;
      };
      const staleStore = service.activeStore();
      await switchProjectMidFlight();

      await staleStore.resumeConversation('sess-x');

      expect(calls).not.toContain('resume_conversation');
      expect(calls).not.toContain('get_conversation');
    });

    it('a stale send failing after a switch does not restart a session on the disposed tab', async () => {
      const sendGate = createDeferred<void>();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'send_message') return sendGate.promise;
        if (cmd === 'list_projects')
          return { projects: [{ name: 'other', dir: '/tmp/other' }], active_project: 'other' };
        return undefined;
      };
      const staleStore = service.activeStore();
      const stale = staleStore.sendMessage('hello');
      await new Promise((r) => setTimeout(r, 0));

      await switchProjectMidFlight();
      sendGate.reject(new Error('session exited'));
      await stale;

      expect(calls).not.toContain('start_chat');
      expect(calls.filter((c) => c === 'send_message')).toHaveLength(1);
    });

    it('a stale send whose restart probe fails as unauthenticated does not flip the project to auth_required', async () => {
      const listGate = createDeferred<never>();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'send_message') throw new Error('session exited');
        if (cmd === 'list_projects') return listGate.promise;
        return undefined;
      };
      const staleStore = service.activeStore();
      const stale = staleStore.sendMessage('hello');
      await new Promise((r) => setTimeout(r, 0));

      await switchProjectMidFlight();
      listGate.reject(new Error('not authenticated'));
      await stale;

      expect(projectState.status()).toBe('switching');
    });

    it('a stale send whose restart probe succeeds after a switch does not start_chat on the disposed tab', async () => {
      const listGate = createDeferred<{ active_project: string | null }>();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'send_message') throw new Error('session exited');
        if (cmd === 'list_projects') return listGate.promise;
        return undefined;
      };
      const staleStore = service.activeStore();
      const stale = staleStore.sendMessage('hello');
      await new Promise((r) => setTimeout(r, 0));

      await switchProjectMidFlight();
      listGate.resolve({ active_project: 'other' });
      await stale;

      expect(calls).not.toContain('start_chat');
      expect(calls.filter((c) => c === 'send_message')).toHaveLength(1);
    });

    it('a stale send whose session restart succeeds after a switch does not re-send into the disposed tab', async () => {
      const startGate = createDeferred<void>();
      const calls: string[] = [];
      let sendCount = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'send_message') {
          sendCount += 1;
          if (sendCount === 1) throw new Error('session exited');
          return undefined;
        }
        if (cmd === 'list_projects')
          return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
        if (cmd === 'start_chat') return startGate.promise;
        return undefined;
      };
      const staleStore = service.activeStore();
      const stale = staleStore.sendMessage('hello');
      await new Promise((r) => setTimeout(r, 0));
      await new Promise((r) => setTimeout(r, 0));
      expect(calls).toContain('start_chat');

      await switchProjectMidFlight();
      startGate.resolve();
      await stale;

      expect(calls.filter((c) => c === 'start_chat')).toHaveLength(1);
      expect(calls.filter((c) => c === 'send_message')).toHaveLength(1);
    });

    it('a stale send made while a session starts is refused, so nothing re-sends after a switch', async () => {
      const startGate = createDeferred<void>();
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'send_message') throw new Error('no active session');
        if (cmd === 'start_chat') return startGate.promise;
        return undefined;
      };
      const staleStore = service.activeStore();
      const starting = staleStore.startChatSession();
      await new Promise((r) => setTimeout(r, 0));
      const stale = staleStore.sendMessage('hello');
      await new Promise((r) => setTimeout(r, 0));

      startGate.resolve();
      await expect(starting).resolves.toBe('started');
      await switchProjectMidFlight();
      await stale;

      expect(calls.filter((c) => c === 'send_message')).toHaveLength(0);
    });
  });

  describe('resumeConversation while a container restart runs', () => {
    let projectState: ProjectStateService;
    let calls: Array<{ cmd: string; sessionId?: unknown }>;
    let pendingRestart: Deferred<typeof APPLIED>;

    beforeEach(async () => {
      projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      projectState.activeProject.set('test');
      await service.init();
      await new Promise((r) => setTimeout(r, 0));
      calls = [];
      pendingRestart = createDeferred<typeof APPLIED>();
      mockTauri.invokeHandler = (cmd: string, args?: Record<string, unknown>) => {
        calls.push({ cmd, sessionId: args?.['sessionId'] });
        if (cmd === 'apply_pending_changes') return pendingRestart.promise;
        return Promise.resolve(undefined);
      };
    });

    function commands(): string[] {
      return calls.map((c) => c.cmd);
    }

    function resumedSessions(): unknown[] {
      return calls.filter((c) => c.cmd === 'resume_conversation').map((c) => c.sessionId);
    }

    it('claims the chat at once and replaces the session only after the restart ends', async () => {
      const restart = projectState.applyChanges('test', null, true);
      const resume = service.activeStore().resumeConversation('sess-picked');
      await new Promise((r) => setTimeout(r, 0));

      expect(commands()).toContain('apply_pending_changes');
      expect(commands()).not.toContain('resume_conversation');
      expect(commands()).not.toContain('get_conversation');
      expect(service.newConversationBlockedReason()).toBe(NEW_CONVERSATION_BUSY);

      pendingRestart.resolve(APPLIED);
      await restart;
      await resume;

      expect(commands().indexOf('resume_conversation')).toBeGreaterThan(
        commands().indexOf('apply_pending_changes')
      );
      expect(service.lastKnownSessionId).toBe('sess-picked');
    });

    it('the restart-complete resume of the prior session yields to the one resumed meanwhile', async () => {
      service.seedSessionId('sess-live');

      const restart = projectState.applyChanges('test', null, true);
      const resume = service.activeStore().resumeConversation('sess-picked');
      pendingRestart.resolve(APPLIED);
      await restart;
      await resume;
      await new Promise((r) => setTimeout(r, 0));

      expect(resumedSessions()).toEqual(['sess-picked']);
      expect(service.lastKnownSessionId).toBe('sess-picked');
    });

    it('still resumes after the restart fails', async () => {
      const restart = projectState.applyChanges('test', null, true);
      const resume = service.activeStore().resumeConversation('sess-picked');
      pendingRestart.reject(new Error('compose failed'));

      await expect(restart).resolves.toBe('failed');
      await resume;

      expect(resumedSessions()).toEqual(['sess-picked']);
      expect(service.lastKnownSessionId).toBe('sess-picked');
    });

    it('also waits out a restart that starts while it waits', async () => {
      const second = createDeferred<typeof APPLIED>();
      const restarts = [pendingRestart, second];
      mockTauri.invokeHandler = (cmd: string, args?: Record<string, unknown>) => {
        calls.push({ cmd, sessionId: args?.['sessionId'] });
        const next = cmd === 'apply_pending_changes' ? restarts.shift() : undefined;
        return next ? next.promise : Promise.resolve(undefined);
      };
      let chained = false;
      projectState.onRestartComplete(() => {
        if (chained) return;
        chained = true;
        void projectState.applyChanges('test', null, true);
      });

      const first = projectState.applyChanges('test', null, true);
      const resume = service.activeStore().resumeConversation('sess-picked');
      pendingRestart.resolve(APPLIED);
      await first;
      await new Promise((r) => setTimeout(r, 0));

      expect(commands().filter((c) => c === 'apply_pending_changes')).toHaveLength(2);
      expect(resumedSessions()).toEqual([]);

      second.resolve(APPLIED);
      await resume;

      expect(resumedSessions()).toEqual(['sess-picked']);
    });

    it('drops the resume when a project switch starts before the restart ends', async () => {
      const restart = projectState.applyChanges('test', null, true);
      const resume = service.activeStore().resumeConversation('sess-of-test');
      await new Promise((r) => setTimeout(r, 0));
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      pendingRestart.resolve(APPLIED);
      await restart;
      await resume;

      expect(resumedSessions()).toEqual([]);
      expect(commands()).not.toContain('get_conversation');
      expect(service.lastKnownSessionId).toBeNull();
    });

    it('drops the resume when a project switch starts and fails back before the restart ends', async () => {
      const restart = projectState.applyChanges('test', null, true);
      const resume = service.activeStore().resumeConversation('sess-of-test');
      await new Promise((r) => setTimeout(r, 0));
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_failed', { project: 'test', error: 'switch failed' });
      expect(projectState.isSettledOn('test')).toBe(true);
      pendingRestart.resolve(APPLIED);
      await restart;
      await resume;

      expect(resumedSessions()).toEqual([]);
      expect(commands()).not.toContain('get_conversation');
    });

    it('drops the resume when the project changes before the restart ends, and frees the chat', async () => {
      const restart = projectState.applyChanges('test', null, true);
      const resume = service.activeStore().resumeConversation('sess-of-test');
      await new Promise((r) => setTimeout(r, 0));
      projectState.activeProject.set('other');
      pendingRestart.resolve(APPLIED);
      await restart;
      await resume;

      expect(resumedSessions()).toEqual([]);
      expect(commands()).not.toContain('get_conversation');
      expect(service.lastKnownSessionId).toBeNull();

      await service.activeStore().resumeConversation('sess-of-other');

      expect(resumedSessions()).toEqual(['sess-of-other']);
    });
  });
});
