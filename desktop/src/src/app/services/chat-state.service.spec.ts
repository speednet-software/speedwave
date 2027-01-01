import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { DEFAULT_ALIAS } from './model-picker.service';
import { TestBed } from '@angular/core/testing';
import {
  ChatStateService,
  CHAT_TAB_CLOSED,
  MAX_CHAT_TABS,
  CHAT_TAB_LIMIT_NOTICE,
  NEW_CONVERSATION_BUSY,
  modelSwitchRefused,
} from './chat-state.service';
import { ProjectStateService } from './project-state.service';
import { ChatSessionStore } from './chat-session-store';
import { ClaudeControlService } from './claude-control.service';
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
          return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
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
    const initialProjectState = TestBed.inject(ProjectStateService);
    initialProjectState.defaultProject.set('test');
    initialProjectState.bootProject.set('test');
    TestBed.tick();

    service._setState({ messages: [], currentBlocks: [], sessionStats: null });
    service.isStreaming = false;
  });

  describe('tabs of several projects', () => {
    it('gives each tab the project it was opened in', async () => {
      const { a, b } = await openTwoProjects();

      expect(service.tabs().get(a)?.project).toBe('acme');
      expect(service.tabs().get(b)?.project).toBe('resql');
      expect(service.activeTabProject()).toBe('resql');
    });

    it('starts the session of a tab for its own project', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      projectState.setStatus('acme', 'ready');
      projectState.setStatus('resql', 'ready');
      const spy = vi.spyOn(mockTauri, 'invoke');
      await openTwoProjects();

      const started = spy.mock.calls
        .filter(([cmd]) => cmd === 'start_chat')
        .map(([, args]) => args as { project: string; tabId: string });
      expect(started.length).toBeGreaterThan(0);
      for (const call of started) {
        expect(call.project).toBe(service.tabs().get(call.tabId)?.project);
      }
    });

    it('routes stream chunks by tab id whichever project the tab belongs to', async () => {
      const { a, b } = await openTwoProjects();

      mockTauri.dispatchEvent('chat_stream', {
        tab_id: a,
        chunk_type: 'SystemInit',
        data: { model: 'm', session_id: 'sid-acme' },
      });

      expect(service.tabs().get(a)?.sessionStats?.session_id).toBe('sid-acme');
      expect(service.tabs().get(b)?.sessionStats).toBeNull();
    });

    it('counts the open tabs of each project', async () => {
      await openTwoProjects();
      await service.openTab('resql');

      expect(service.tabCounts().get('acme')).toBe(1);
      expect(service.tabCounts().get('resql')).toBe(2);
      expect(service.tabCounts().get('other')).toBeUndefined();
    });

    it('opens a new tab in the project of the active tab', async () => {
      await openTwoProjects();

      const id = await service.openTabInCurrentProject();

      expect(service.tabs().get(id)?.project).toBe('resql');
    });

    it('opens the first tab of an empty strip in the default project after the last tab closed', async () => {
      await openTwoProjects();
      for (const id of Array.from(service.tabs().keys())) await service.requestCloseTab(id);

      expect(service.tabs().size).toBe(1);
      expect(service.activeTabProject()).toBe('test');
    });

    describe('with no project registered', () => {
      it('opens no tab from the current project and says why', async () => {
        await removeEveryProject();

        expect(service.newTabBlockedReason()).toBe('Open a project first.');
        await expect(service.openTabInCurrentProject()).rejects.toThrow('Open a project first.');
        expect(service.tabs().size).toBe(0);
      });

      it('opens no tab to resume a conversation', async () => {
        await removeEveryProject();
        const spy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('sid-1');

        expect(service.tabs().size).toBe(0);
        expect(spy.mock.calls.some(([cmd]) => cmd === 'start_chat')).toBe(false);
      });

      async function removeEveryProject(): Promise<void> {
        TestBed.inject(ProjectStateService).defaultProject.set(null);
        for (const id of Array.from(service.tabs().keys())) await service.requestCloseTab(id);
        TestBed.tick();
      }
    });

    it('blocks a new tab at the limit and says why', async () => {
      while (service.canOpenTab()) await service.openTab('acme');

      expect(service.tabs().size).toBe(MAX_CHAT_TABS);
      expect(service.newChatBlockedReason()).toBe(CHAT_TAB_LIMIT_NOTICE);
      await expect(service.openTab('resql')).rejects.toThrow();
    });

    it('app start opens exactly one tab, in the default project of several', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'list_projects'
          ? {
              projects: [
                { name: 'a', dir: '/tmp/a' },
                { name: 'b', dir: '/tmp/b' },
              ],
              default_project: 'b',
            }
          : undefined;
      projectState.defaultProject.set(null);
      for (const id of Array.from(service.tabs().keys())) await service.requestCloseTab(id);

      await projectState.init();
      TestBed.tick();

      expect(service.tabs().size).toBe(1);
      expect(service.activeTabProject()).toBe('b');
    });

    it('closing one tab at the limit opens the new-tab controls again', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      projectState.setStatus('acme', 'ready');
      let last = '';
      while (service.canOpenTab()) last = await service.openTab('acme');
      expect(service.newChatBlockedReason()).toBe(CHAT_TAB_LIMIT_NOTICE);

      await service.requestCloseTab(last);

      expect(service.canOpenTab()).toBe(true);
      expect(service.newChatBlockedReason()).toBe('');
    });

    it('opens the replacement tab of a removed default project in the first remaining project', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await service.openTab('test');
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'list_projects'
          ? {
              projects: [
                { name: 'acme', dir: '/tmp/a' },
                { name: 'resql', dir: '/tmp/r' },
              ],
              default_project: 'acme',
            }
          : undefined;

      await projectState.removeProject('test');
      await vi.waitFor(() => expect(service.activeTabProject()).toBe('acme'));

      expect(service.tabs().size).toBe(1);
      expect(projectState.defaultProject()).toBe('acme');
    });

    it('opens no tab and shows the no-project state once the last project is removed', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      for (const id of Array.from(service.tabs().keys())) await service.requestCloseTab(id);
      await service.openTab('test');
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'list_projects' ? { projects: [], default_project: null } : undefined;
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await projectState.removeProject('test');
      await vi.waitFor(() => expect(service.tabs().size).toBe(0));

      expect(service.activeTabProject()).toBeNull();
      expect(service.activeStore().newConversationBlockedReason()).toBe('Open a project first.');
      expect(invokeSpy.mock.calls.filter(([cmd]) => cmd === 'start_chat')).toHaveLength(0);
    });

    it('starts the stack of a project that is not running when its first tab opens', async () => {
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) =>
        cmd === 'check_containers_running' && args?.['project'] === 'acme'
          ? false
          : handler(cmd, args);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await service.openTab('acme');

      await vi.waitFor(() =>
        expect(invokeSpy).toHaveBeenCalledWith('start_containers', { project: 'acme' })
      );
    });

    it('keeps the tabs of other projects answering while a new project stack starts', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      projectState.setStatus('test', 'ready');
      await service.init();
      const first = service.activeTabId();
      const pendingStart = createDeferred<undefined>();
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'check_containers_running' && args?.['project'] === 'acme') return false;
        if (cmd === 'start_containers' && args?.['project'] === 'acme') return pendingStart.promise;
        return handler(cmd, args);
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      const starting = await service.openTab('acme');
      await vi.waitFor(() =>
        expect(invokeSpy).toHaveBeenCalledWith('start_containers', { project: 'acme' })
      );

      expect(projectState.statusOf('acme')).not.toBe('ready');
      expect(service.tabs().get(starting)?.newConversationBlockedReason()).toBe(
        NEW_CONVERSATION_BUSY
      );
      service.activateTab(first);
      await service.sendMessage('still working');
      expect(invokeSpy).toHaveBeenCalledWith(
        'send_message',
        expect.objectContaining({ tabId: first })
      );
      expect(service.tabs().get(first)?.newConversationBlockedReason()).not.toBe(
        NEW_CONVERSATION_BUSY
      );

      pendingStart.resolve(undefined);
    });

    it('closes the tabs of a removed project and keeps the others', async () => {
      const { a, b } = await openTwoProjects();
      await service.init();

      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'list_projects'
          ? { projects: [{ name: 'acme', dir: '/tmp/a' }], default_project: 'acme' }
          : undefined;
      await TestBed.inject(ProjectStateService).removeProject('resql');
      await vi.waitFor(() => expect(service.tabs().has(b)).toBe(false));

      expect(service.tabs().has(a)).toBe(true);
    });

    async function openTwoProjects(): Promise<{ a: string; b: string }> {
      const a = await service.openTab('acme');
      const b = await service.openTab('resql');
      return { a, b };
    }
  });

  describe('setupStreamListener error handling', () => {
    it('surfaces stream listener error to projectState when running in Tauri', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      mockTauri.isRunningInTauri = () => true;
      mockTauri.listen = async () => {
        throw new Error('WebSocket unavailable');
      };

      await service.init();
      expect(projectState.statusOf('test')).toBe('error');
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
          return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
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

    it('does not start a second session on a bare container-restart ready with no prior switching', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();
      await new Promise((r) => setTimeout(r, 0));
      const spy = vi.spyOn(mockTauri, 'invoke');

      await projectState.applyChanges('test', null, true);

      expect(projectState.statusOf('test')).toBe('ready');
      expect(spy.mock.calls.filter(([cmd]) => cmd === 'start_chat')).toHaveLength(0);
    });
  });

  describe('attach_chat on a webview boot', () => {
    it('reads attach_chat before the first chat session starts', async () => {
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

      expect(order.indexOf('attach_chat')).toBeGreaterThanOrEqual(0);
      expect(order.indexOf('attach_chat')).toBeLessThan(order.indexOf('start_chat'));
    });

    it('reads attach_chat once for a second init() of the same service instance', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.init();
      await new Promise((r) => setTimeout(r, 0));
      await service.init();
      await new Promise((r) => setTimeout(r, 0));

      expect(spy.mock.calls.filter(([cmd]) => cmd === 'attach_chat')).toHaveLength(1);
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

    const NO_PROVIDER = {
      api_key_configured: false,
      oauth_authenticated: false,
      needs_anthropic_auth: false,
      provider_configured: false,
    };

    let calls: { cmd: string; args?: Record<string, unknown> }[];
    let failingSessions: string[];
    let projectAnswers: Record<string, Record<string, () => unknown>>;

    type SnapshotTab = {
      tab_id: string;
      project: string;
      session_id: string | null;
      running: boolean;
      history_until: number | null;
      last_seq: number;
      session_info: { state: string };
      turn: {
        chunks: unknown[];
        truncated: boolean;
        prompt: string | null;
        attachments: unknown[];
      };
    };

    function liveTab(
      id: string,
      session: string | null,
      over: Partial<SnapshotTab> = {}
    ): SnapshotTab {
      return {
        tab_id: id,
        project: 'test',
        session_id: session,
        running: true,
        history_until: 100,
        last_seq: 0,
        session_info: { state: 'pending' },
        turn: {
          chunks: [
            { chunk_type: 'TurnStarted', data: { origin: 'user' } },
            { chunk_type: 'Text', data: { content: 'Check' } },
            { chunk_type: 'Text', data: { content: 'ing' } },
          ],
          truncated: false,
          prompt: null,
          attachments: [],
        },
        ...over,
      };
    }

    let snapshotTabs: SnapshotTab[];

    function answerWith(saved: SavedCard[], active: string | null, tabs: SnapshotTab[] = []): void {
      snapshotTabs = tabs;
      calls = [];
      failingSessions = [];
      projectAnswers = {};
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        calls.push({ cmd, args });
        switch (cmd) {
          case 'attach_chat':
            return { cards: { cards: saved, active_card_id: active }, tabs: snapshotTabs };
          case 'resume_conversation':
            if (failingSessions.includes(args?.['sessionId'] as string)) {
              throw new Error('transcript gone');
            }
            return undefined;
          case 'get_conversation':
            return { session_id: args?.['sessionId'], messages: [] };
          default: {
            const own = projectAnswers[args?.['project'] as string]?.[cmd];
            return own ? own() : base(cmd, args);
          }
        }
      };
    }

    function indexOfCall(cmd: string, project: string): number {
      return calls.findIndex((c) => c.cmd === cmd && c.args?.['project'] === project);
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

    function openedCards(): string[] {
      return invoked('open_chat_card').map((a) => a['tabId'] as string);
    }

    function activations(): string[] {
      return invoked('set_active_chat_card').map((a) => a['tabId'] as string);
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

      it('restores each card in the project it was saved with', async () => {
        answerWith([card(CARD_A, SESSION_A, false, 'other'), card(CARD_B, SESSION_B)], CARD_A);

        await startApp();

        expect(Array.from(service.tabs().keys())).toEqual([CARD_A, CARD_B]);
        expect(service.tabs().get(CARD_A)!.project).toBe('other');
        expect(service.tabs().get(CARD_B)!.project).toBe('test');
        expect(invoked('resume_conversation')).toEqual(
          expect.arrayContaining([
            expect.objectContaining({ sessionId: SESSION_A, project: 'other' }),
            expect.objectContaining({ sessionId: SESSION_B, project: 'test' }),
          ])
        );
      });

      it('resumes a card of a project nothing started only after that project is started and ready', async () => {
        answerWith([card(CARD_A, SESSION_A, true, 'other'), card(CARD_B, SESSION_B)], CARD_B);
        const started = createDeferred<void>();
        projectAnswers['other'] = {
          check_containers_running: () => false,
          start_containers: () => started.promise,
        };
        const projectState = TestBed.inject(ProjectStateService);
        const ensureStarted = vi.spyOn(projectState, 'ensureStarted');

        await startApp();

        expect(ensureStarted).toHaveBeenCalledWith('other');
        expect(projectState.statusOf('other')).toBe('starting');
        expect(invoked('resume_conversation')).toEqual([
          expect.objectContaining({ sessionId: SESSION_B }),
        ]);
        expect(service.tabs().get(CARD_A)!.lastKnownSessionId).toBe(SESSION_A);

        started.resolve();
        await vi.waitFor(() => expect(service.tabs().get(CARD_A)!.sessionEnded()).toBe(false));

        expect(indexOfCall('start_containers', 'other')).toBeGreaterThanOrEqual(0);
        expect(indexOfCall('start_containers', 'other')).toBeLessThan(
          indexOfCall('resume_conversation', 'other')
        );
        expect(invoked('resume_conversation')[1]).toEqual(
          expect.objectContaining({ sessionId: SESSION_A, tabId: CARD_A, project: 'other' })
        );
        expect(service.tabs().get(CARD_A)!.sessionEnded()).toBe(false);
        expect(service.tabs().get(CARD_A)!.messages.at(-1)?.blocks[0]).toEqual(
          expect.objectContaining({ type: 'error', kind: 'generic' })
        );
      });

      it('marks a held card cut off mid-turn once, when its resume succeeds', async () => {
        answerWith([card(CARD_A, SESSION_A, true, 'other')], CARD_A);
        projectAnswers['other'] = { get_auth_status: () => NO_PROVIDER };
        const projectState = TestBed.inject(ProjectStateService);

        await startApp();

        expect(service.tabs().get(CARD_A)!.messages).toEqual([]);

        projectState.applyAuthStatus('other', {
          ...NO_PROVIDER,
          provider_configured: true,
        } as never);
        await vi.waitFor(() => expect(service.tabs().get(CARD_A)!.sessionEnded()).toBe(false));

        const marks = service
          .tabs()
          .get(CARD_A)!
          .messages.filter((m) => m.blocks.some((b) => b.type === 'error'));
        expect(marks).toHaveLength(1);
      });

      it('keeps a held card open with the error when its resume fails once the project is ready', async () => {
        answerWith([card(CARD_A, SESSION_A, false, 'other'), card(CARD_B, SESSION_B)], CARD_B);
        projectAnswers['other'] = { get_auth_status: () => NO_PROVIDER };
        failingSessions.push(SESSION_A);
        const projectState = TestBed.inject(ProjectStateService);
        await startApp();

        projectState.applyAuthStatus('other', {
          ...NO_PROVIDER,
          provider_configured: true,
        } as never);
        await vi.waitFor(() =>
          expect(service.tabs().get(CARD_A)!.messages.at(-1)?.blocks[0]).toEqual(
            expect.objectContaining({
              type: 'error',
              content: expect.stringContaining('Failed to resume session'),
            })
          )
        );

        expect(indexOfCall('resume_conversation', 'other')).not.toBe(-1);
        expect(Array.from(service.tabs().keys())).toEqual([CARD_A, CARD_B]);
        expect(service.tabs().get(CARD_A)!.sessionEnded()).toBe(true);
        expect(service.tabs().get(CARD_A)!.lastKnownSessionId).toBe(SESSION_A);
        expect(invoked('close_chat_tab')).toEqual([]);
      });

      it('keeps a card open and unresumed when its project fails to start', async () => {
        answerWith([card(CARD_A, SESSION_A, false, 'other'), card(CARD_B, SESSION_B)], CARD_A);
        projectAnswers['other'] = {
          check_containers_running: () => false,
          start_containers: () => Promise.reject(new Error('engine down')),
        };

        await startApp();

        expect(TestBed.inject(ProjectStateService).statusOf('other')).toBe('error');
        expect(Array.from(service.tabs().keys())).toEqual([CARD_A, CARD_B]);
        expect(service.activeTabId()).toBe(CARD_A);
        expect(service.activeTabStatus()).toBe('error');
        expect(indexOfCall('resume_conversation', 'other')).toBe(-1);
        expect(invoked('close_chat_tab')).toEqual([]);
        expect(invoked('get_auth_status').filter((a) => a['project'] === 'other')).toEqual([]);
      });

      it('keeps a card of a project without a provider open and resumes it once the project is ready', async () => {
        answerWith([card(CARD_A, SESSION_A, false, 'other')], CARD_A);
        projectAnswers['other'] = { get_auth_status: () => NO_PROVIDER };
        const projectState = TestBed.inject(ProjectStateService);

        await startApp();

        expect(projectState.statusOf('other')).toBe('no_provider');
        expect(Array.from(service.tabs().keys())).toEqual([CARD_A]);
        expect(invoked('resume_conversation')).toEqual([]);
        expect(invoked('close_chat_tab')).toEqual([]);

        projectState.applyAuthStatus('other', {
          ...NO_PROVIDER,
          provider_configured: true,
        } as never);
        await vi.waitFor(() => expect(invoked('resume_conversation')).toHaveLength(1));

        expect(invoked('resume_conversation')[0]).toEqual(
          expect.objectContaining({ sessionId: SESSION_A, tabId: CARD_A, project: 'other' })
        );
      });

      it('restores the cards of another project while the default project has no provider', async () => {
        answerWith([card(CARD_A, SESSION_A, false, 'other'), card(CARD_B, SESSION_B)], CARD_A);
        projectAnswers['test'] = { get_auth_status: () => NO_PROVIDER };

        await startApp();
        await vi.waitFor(() => expect(indexOfCall('resume_conversation', 'other')).not.toBe(-1));

        expect(TestBed.inject(ProjectStateService).status()).toBe('no_provider');
        expect(Array.from(service.tabs().keys())).toEqual([CARD_A, CARD_B]);
        expect(indexOfCall('resume_conversation', 'test')).toBe(-1);
      });

      it('leaves a held card alone when it was closed before its project became ready', async () => {
        answerWith([card(CARD_A, SESSION_A, false, 'other'), card(CARD_B, SESSION_B)], CARD_B);
        projectAnswers['other'] = { get_auth_status: () => NO_PROVIDER };
        const projectState = TestBed.inject(ProjectStateService);
        await startApp();

        await service.requestCloseTab(CARD_A);
        projectState.applyAuthStatus('other', {
          ...NO_PROVIDER,
          provider_configured: true,
        } as never);
        await Promise.resolve();

        expect(indexOfCall('resume_conversation', 'other')).toBe(-1);
      });

      it('starts with one empty card when nothing was saved', async () => {
        answerWith([], null);

        await startApp();

        expect(service.tabs().size).toBe(1);
        expect(invoked('resume_conversation')).toEqual([]);
        expect(invoked('start_chat')).toHaveLength(1);
      });

      it('opens a card in the default project when the saved cards cannot be loaded', async () => {
        answerWith([], null);
        const answer = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'attach_chat') throw new Error('unreadable');
          return answer(cmd, args);
        };

        await startApp();

        expect(service.tabs().size).toBe(1);
        expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('attach_chat'));
      });

      it('opens no card in the module in a session whose saved cards could not be loaded', async () => {
        answerWith([], null);
        const answer = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'attach_chat') throw new Error('the registered projects could not be read');
          return answer(cmd, args);
        };

        await startApp();
        const opened = await service.openTab('test');
        TestBed.tick();
        await vi.waitFor(() => expect(invoked('start_chat')).toHaveLength(2));

        expect(service.tabs().has(opened)).toBe(true);
        expect(invoked('open_chat_card')).toEqual([]);
        expect(invoked('set_active_chat_card')).toEqual([]);
      });

      describe('while tabs are already open', () => {
        let loaded: Deferred<void>;

        async function startWithPendingRestore(saved: SavedCard[], active: string): Promise<void> {
          answerWith(saved, active);
          loaded = createDeferred<void>();
          const answer = mockTauri.invokeHandler;
          mockTauri.invokeHandler = async (cmd, args) => {
            if (cmd === 'attach_chat') await loaded.promise;
            return answer(cmd, args);
          };
          await TestBed.inject(ProjectStateService).init();
          void service.init();
        }

        async function finishRestore(): Promise<void> {
          loaded.resolve();
          await vi.waitFor(() => {
            TestBed.tick();
            expect(activations().length).toBeGreaterThan(0);
          });
        }

        it('replaces the placeholder card nobody touched without closing a backend tab', async () => {
          await startWithPendingRestore([card(CARD_A, SESSION_A)], CARD_A);
          const placeholder = service.activeStore();
          const dispose = vi.spyOn(placeholder, 'dispose');

          await finishRestore();

          expect(Array.from(service.tabs().keys())).toEqual([CARD_A]);
          expect(service.activeTabId()).toBe(CARD_A);
          expect(dispose).toHaveBeenCalledTimes(1);
          expect(invoked('close_chat_tab')).toEqual([]);
        });

        it('keeps a tab opened in another project and leaves it active', async () => {
          await startWithPendingRestore([card(CARD_A, SESSION_A), card(CARD_B, null)], CARD_B);
          const opened = await service.openTab('other');
          const store = service.tabs().get(opened)!;
          const dispose = vi.spyOn(store, 'dispose');

          await finishRestore();

          expect(Array.from(service.tabs().keys())).toEqual([CARD_A, CARD_B, opened]);
          expect(service.tabs().get(opened)).toBe(store);
          expect(dispose).not.toHaveBeenCalled();
          expect(invoked('close_chat_tab')).toEqual([]);
          expect(service.activeTabId()).toBe(opened);
          expect(invoked('resume_conversation')).toEqual([
            expect.objectContaining({ sessionId: SESSION_A, tabId: CARD_A }),
          ]);
          expect(openedCards()).toEqual([opened]);
          expect(activations().at(-1)).toBe(opened);
        });

        it('keeps the placeholder card once something was typed into it and starts its session', async () => {
          await startWithPendingRestore([card(CARD_A, SESSION_A)], CARD_A);
          const placeholder = service.activeStore();
          placeholder.composerDraft.set('half a thought');

          await finishRestore();

          expect(Array.from(service.tabs().keys())).toEqual([CARD_A, placeholder.tabId]);
          expect(service.activeTabId()).toBe(placeholder.tabId);
          expect(invoked('start_chat')).toEqual([
            expect.objectContaining({ tabId: placeholder.tabId }),
          ]);
        });

        it('drops the saved cards that do not fit beside the open tabs', async () => {
          const saved = Array.from({ length: MAX_CHAT_TABS }, (_, i) =>
            card(`550e8400-e29b-41d4-a716-${String(i).padStart(12, '0')}`, null)
          );
          await startWithPendingRestore(saved, saved[0].card_id);
          const first = await service.openTab('other');
          const second = await service.openTab('other');

          await finishRestore();

          const kept = saved.slice(0, MAX_CHAT_TABS - 2).map((c) => c.card_id);
          expect(Array.from(service.tabs().keys())).toEqual([...kept, first, second]);
          expect(service.tabs().size).toBe(MAX_CHAT_TABS);
          expect(mockLogger.warn).toHaveBeenCalledWith(
            expect.stringContaining('skipped 2 saved cards')
          );
          expect(invoked('close_chat_tab')).toEqual(
            saved.slice(-2).map((c) => expect.objectContaining({ tabId: c.card_id }))
          );
          expect(openedCards()).toEqual([first, second]);
        });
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

    describe('webview reload with a live process', () => {
      function streamed(id: string, content: string): void {
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: id,
          chunk_type: 'Text',
          data: { content },
        });
      }

      function shownText(id: string): string {
        return JSON.stringify(service.tabs().get(id)!.currentBlocksFromState());
      }

      it('attaches a running card without starting or resuming its session', async () => {
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [liveTab(CARD_A, SESSION_A)]);

        await startApp();

        expect(Array.from(service.tabs().keys())).toEqual([CARD_A]);
        expect(invoked('start_chat')).toEqual([]);
        expect(invoked('resume_conversation')).toEqual([]);
        expect(invoked('close_chat_tab')).toEqual([]);
        expect(invoked('stop_chat')).toEqual([]);
        expect(service.tabs().get(CARD_A)!.lastKnownSessionId).toBe(SESSION_A);
      });

      it('loads the history up to the offset the running turn started at', async () => {
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [
          liveTab(CARD_A, SESSION_A, { history_until: 4321 }),
        ]);

        await startApp();

        expect(invoked('get_conversation')).toEqual([
          { project: 'test', sessionId: SESSION_A, untilOffset: 4321 },
        ]);
      });

      it('loads the whole history when the turn outgrew its buffer', async () => {
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [
          liveTab(CARD_A, SESSION_A, {
            turn: { chunks: [], truncated: true, prompt: null, attachments: [] },
          }),
        ]);

        await startApp();

        const [request] = invoked('get_conversation');
        expect(request).toEqual({ project: 'test', sessionId: SESSION_A });
        expect(request).not.toHaveProperty('untilOffset');
      });

      it('replays the buffered turn in order into the card', async () => {
        const receive = vi.spyOn(ChatSessionStore.prototype, 'receiveChunk');
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [liveTab(CARD_A, SESSION_A)]);

        await startApp();

        expect(receive.mock.calls.map(([chunk]) => chunk)).toEqual([
          { chunk_type: 'TurnStarted', data: { origin: 'user' } },
          { chunk_type: 'Text', data: { content: 'Check' } },
          { chunk_type: 'Text', data: { content: 'ing' } },
        ]);
        expect(service.tabs().get(CARD_A)!.isStreaming).toBe(true);
        expect(shownText(CARD_A)).toContain('Checking');
        receive.mockRestore();
      });

      it('takes the session info of the tab from the snapshot', async () => {
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [
          liveTab(CARD_A, SESSION_A, { session_info: { state: 'pending' } }),
        ]);

        await startApp();

        expect(TestBed.inject(ClaudeControlService).sessionInfoState('test')).toEqual({
          state: 'pending',
        });
      });

      it('keeps a session info pushed for a later card while an earlier card loads its history', async () => {
        const otherState = { state: 'ready', info: { models: [], account: {} } };
        answerWith(
          [card(CARD_A, SESSION_A, true), card(CARD_B, SESSION_B, true, 'other')],
          CARD_A,
          [
            liveTab(CARD_A, SESSION_A),
            liveTab(CARD_B, SESSION_B, { project: 'other', session_info: { state: 'pending' } }),
          ]
        );
        const held = holdHistoryOf(SESSION_A);
        void startApp();
        await vi.waitFor(() => expect(held.requested()).toBe(true));

        mockTauri.dispatchEvent('chat_session_info', {
          project: 'other',
          tab_id: CARD_B,
          status: otherState,
          seq: 1,
        });
        held.release();
        await vi.waitFor(() => expect(service.tabs().size).toBe(2));
        await new Promise((r) => setTimeout(r, 20));

        expect(TestBed.inject(ClaudeControlService).sessionInfoState('other')).toEqual(otherState);
      });

      it('attaches a running card that has no session id yet, without any start', async () => {
        answerWith([card(CARD_A, null)], CARD_A, [liveTab(CARD_A, null, { history_until: null })]);

        await startApp();

        expect(Array.from(service.tabs().keys())).toEqual([CARD_A]);
        expect(invoked('start_chat')).toEqual([]);
        expect(invoked('resume_conversation')).toEqual([]);
        expect(invoked('get_conversation')).toEqual([]);
        expect(invoked('close_chat_tab')).toEqual([]);
        expect(invoked('stop_chat')).toEqual([]);
      });

      it('replays the turn and takes the session info of a running card without a session id', async () => {
        answerWith([card(CARD_A, null)], CARD_A, [liveTab(CARD_A, null, { history_until: null })]);

        await startApp();

        expect(service.tabs().get(CARD_A)!.isStreaming).toBe(true);
        expect(shownText(CARD_A)).toContain('Checking');
        expect(TestBed.inject(ClaudeControlService).sessionInfoState('test')).toEqual({
          state: 'pending',
        });
      });

      it('shows a running card between two turns as idle', async () => {
        answerWith([card(CARD_A, SESSION_A)], CARD_A, [
          liveTab(CARD_A, SESSION_A, {
            history_until: null,
            turn: { chunks: [], truncated: false, prompt: null, attachments: [] },
          }),
        ]);

        await startApp();

        expect(service.tabs().get(CARD_A)!.isStreaming).toBe(false);
        expect(invoked('get_conversation')).toEqual([{ project: 'test', sessionId: SESSION_A }]);
        expect(invoked('start_chat')).toEqual([]);
      });

      it('keeps a chunk that arrives while the history loads and applies it after the replay', async () => {
        const history = createDeferred<void>();
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [liveTab(CARD_A, SESSION_A)]);
        const answer = mockTauri.invokeHandler;
        let requested = false;
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'get_conversation') {
            requested = true;
            await history.promise;
          }
          return answer(cmd, args);
        };
        void startApp();
        await vi.waitFor(() => expect(requested).toBe(true));

        streamed(CARD_A, ' now');
        history.resolve();
        await vi.waitFor(() => expect(shownText(CARD_A)).toContain('Checking now'));
      });

      describe('events the snapshot already holds', () => {
        async function attachedAt(seq: number): Promise<void> {
          answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [
            liveTab(CARD_A, SESSION_A, { last_seq: seq }),
          ]);
          await startApp();
        }

        function switchFailed(tabId: string, seq?: number): void {
          mockTauri.dispatchEvent(CLAUDE_MODEL_SWITCH_FAILED_EVENT, {
            project: 'test',
            tab_id: tabId,
            model: 'm',
            reason: 'model not found',
            ...(seq === undefined ? {} : { seq }),
          });
        }

        function titled(tabId: string, title: string, seq?: number): void {
          mockTauri.dispatchEvent(CHAT_TITLE_CHANGED_EVENT, {
            project: 'test',
            tab_id: tabId,
            session_id: SESSION_A,
            title,
            ...(seq === undefined ? {} : { seq }),
          });
        }

        it('shows a model switch failure at or below the snapshot number', async () => {
          await attachedAt(8);

          switchFailed(CARD_A, 8);

          expect(service.tabs().get(CARD_A)?.modelSelectionError()).toBe(
            modelSwitchRefused('model not found')
          );
        });

        it('shows a model switch failure after the snapshot number', async () => {
          await attachedAt(8);

          switchFailed(CARD_A, 9);

          expect(service.tabs().get(CARD_A)?.modelSelectionError()).toBe(
            modelSwitchRefused('model not found')
          );
        });

        it('shows a model switch failure without a number', async () => {
          await attachedAt(8);

          switchFailed(CARD_A);

          expect(service.tabs().get(CARD_A)?.modelSelectionError()).toBe(
            modelSwitchRefused('model not found')
          );
        });

        it('applies a title change at or below the snapshot number', async () => {
          await attachedAt(8);

          titled(CARD_A, 'Old title', 7);
          TestBed.tick();

          expect(service.tabs().get(CARD_A)?.title()).toBe('Old title');
          expect(service.lastTitleChange()?.title).toBe('Old title');
        });

        it('applies a title change after the snapshot number', async () => {
          await attachedAt(8);

          titled(CARD_A, 'New title', 9);
          TestBed.tick();

          expect(service.tabs().get(CARD_A)?.title()).toBe('New title');
          expect(service.lastTitleChange()?.title).toBe('New title');
        });

        it('applies a title change without a number', async () => {
          await attachedAt(8);

          titled(CARD_A, 'Plain title');
          TestBed.tick();

          expect(service.tabs().get(CARD_A)?.title()).toBe('Plain title');
        });

        it('does not apply the cursor of one tab to the events of another', async () => {
          answerWith([card(CARD_A, SESSION_A, true), card(CARD_B, SESSION_B, false)], CARD_A, [
            liveTab(CARD_A, SESSION_A, { last_seq: 8 }),
          ]);
          await startApp();

          switchFailed(CARD_B, 3);

          expect(service.tabs().get(CARD_B)?.modelSelectionError()).toBe(
            modelSwitchRefused('model not found')
          );
        });
      });

      it('drops a chunk the snapshot holds when its event arrives after the attach', async () => {
        answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [
          liveTab(CARD_A, SESSION_A, { last_seq: 8 }),
        ]);
        await startApp();

        mockTauri.dispatchEvent('chat_stream', {
          tab_id: CARD_A,
          chunk_type: 'Text',
          data: { content: ' again' },
          seq: 8,
        });
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: CARD_A,
          chunk_type: 'Text',
          data: { content: ' now' },
          seq: 9,
        });

        expect(shownText(CARD_A)).toContain('Checking now');
        expect(shownText(CARD_A)).not.toContain('again');
      });

      function holdHistoryOf(session: string): { release: () => void; requested: () => boolean } {
        const history = createDeferred<void>();
        const answer = mockTauri.invokeHandler;
        let requested = false;
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'get_conversation' && args?.['sessionId'] === session) {
            requested = true;
            await history.promise;
          }
          return answer(cmd, args);
        };
        return { release: () => history.resolve(), requested: () => requested };
      }

      function ended(id: string, session: string): void {
        mockTauri.dispatchEvent('chat_stream', {
          tab_id: id,
          chunk_type: 'Result',
          data: { session_id: session },
        });
      }

      function assistantText(id: string): string {
        return JSON.stringify(service.tabs().get(id)!.messagesFromState());
      }

      it('keeps the end of a second running turn that arrives while the first card loads', async () => {
        answerWith([card(CARD_A, SESSION_A, true), card(CARD_B, SESSION_B, true)], CARD_A, [
          liveTab(CARD_A, SESSION_A),
          liveTab(CARD_B, SESSION_B),
        ]);
        const slow = holdHistoryOf(SESSION_A);
        void startApp();
        await vi.waitFor(() => expect(slow.requested()).toBe(true));

        streamed(CARD_B, ' on');
        ended(CARD_B, SESSION_B);
        slow.release();
        await vi.waitFor(() => expect(shownText(CARD_A)).toContain('Checking'));
        await vi.waitFor(() => expect(service.tabs().get(CARD_B)!.isStreaming).toBe(false));

        expect(assistantText(CARD_B)).toContain('Checking on');
        expect(service.tabs().get(CARD_A)!.isStreaming).toBe(true);
      });

      it('applies a chunk of a kept running card that arrives between the snapshot and its replay', async () => {
        answerWith([card(CARD_A, SESSION_A, true), card(CARD_B, SESSION_B, true)], CARD_A, [
          liveTab(CARD_A, SESSION_A),
          liveTab(CARD_B, SESSION_B),
        ]);
        await startApp();
        const slow = holdHistoryOf(SESSION_A);

        mockTauri.dispatchEvent('chat_resync_required', null);
        await vi.waitFor(() => expect(slow.requested()).toBe(true));
        streamed(CARD_B, ' on');
        ended(CARD_B, SESSION_B);
        slow.release();
        await vi.waitFor(() => expect(invoked('get_conversation')).toHaveLength(4));
        await vi.waitFor(() => expect(service.tabs().get(CARD_B)!.isStreaming).toBe(false));

        expect(assistantText(CARD_B)).toContain('Checking on');
      });

      it('restores the cards as before when no tab runs', async () => {
        answerWith([card(CARD_A, SESSION_A), card(CARD_B, null)], CARD_A, [
          liveTab(CARD_A, SESSION_A, { running: false, history_until: null }),
        ]);

        await startApp();

        expect(Array.from(service.tabs().keys())).toEqual([CARD_A, CARD_B]);
        expect(invoked('resume_conversation')).toEqual([
          expect.objectContaining({ sessionId: SESSION_A, tabId: CARD_A }),
        ]);
        expect(invoked('start_chat')).toEqual([expect.objectContaining({ tabId: CARD_B })]);
      });

      it('attaches the running card and resumes the idle one', async () => {
        answerWith([card(CARD_A, SESSION_A, true), card(CARD_B, SESSION_B)], CARD_A, [
          liveTab(CARD_A, SESSION_A),
        ]);

        await startApp();

        expect(invoked('resume_conversation')).toEqual([
          expect.objectContaining({ sessionId: SESSION_B, tabId: CARD_B }),
        ]);
        expect(shownText(CARD_A)).toContain('Checking');
      });

      describe('chat_resync_required', () => {
        it('reads attach_chat again', async () => {
          answerWith([card(CARD_A, SESSION_A)], CARD_A);
          await startApp();
          const before = invoked('attach_chat').length;

          mockTauri.dispatchEvent('chat_resync_required', null);
          await vi.waitFor(() => expect(invoked('attach_chat')).toHaveLength(before + 1));
        });

        it('rebuilds a running card in place without a second store or a second subscription', async () => {
          answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [liveTab(CARD_A, SESSION_A)]);
          await startApp();
          const store = service.tabs().get(CARD_A)!;
          snapshotTabs = [
            liveTab(CARD_A, SESSION_A, {
              turn: {
                chunks: [
                  { chunk_type: 'TurnStarted', data: { origin: 'user' } },
                  { chunk_type: 'Text', data: { content: 'Checking more' } },
                ],
                truncated: false,
                prompt: null,
                attachments: [],
              },
            }),
          ];

          mockTauri.dispatchEvent('chat_resync_required', null);
          await vi.waitFor(() => expect(invoked('get_conversation')).toHaveLength(2));
          await vi.waitFor(() => expect(shownText(CARD_A)).toContain('Checking more'));
          streamed(CARD_A, '!');

          expect(service.tabs().size).toBe(1);
          expect(service.tabs().get(CARD_A)).toBe(store);
          expect(shownText(CARD_A)).toContain('Checking more!');
          expect(shownText(CARD_A)).not.toContain('CheckingChecking');
          expect(invoked('start_chat')).toEqual([]);
          expect(invoked('resume_conversation')).toEqual([]);
          expect(invoked('close_chat_tab')).toEqual([]);
        });

        it('adds a card the webview lacks and leaves the cards it has', async () => {
          answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [liveTab(CARD_A, SESSION_A)]);
          await startApp();
          const store = service.tabs().get(CARD_A)!;
          const dispose = vi.spyOn(store, 'dispose');
          answerWith([card(CARD_A, SESSION_A, true), card(CARD_B, SESSION_B, true)], CARD_A, [
            liveTab(CARD_A, SESSION_A),
            liveTab(CARD_B, SESSION_B),
          ]);

          mockTauri.dispatchEvent('chat_resync_required', null);
          await vi.waitFor(() => expect(service.tabs().has(CARD_B)).toBe(true));
          await vi.waitFor(() => expect(shownText(CARD_B)).toContain('Checking'));

          expect(Array.from(service.tabs().keys())).toEqual([CARD_B, CARD_A]);
          expect(service.tabs().get(CARD_A)).toBe(store);
          expect(dispose).not.toHaveBeenCalled();
          expect(invoked('start_chat')).toEqual([]);
          expect(invoked('resume_conversation')).toEqual([]);
        });

        it('handles two events in a row one after the other', async () => {
          answerWith([card(CARD_A, SESSION_A, true)], CARD_A, [liveTab(CARD_A, SESSION_A)]);
          await startApp();

          mockTauri.dispatchEvent('chat_resync_required', null);
          mockTauri.dispatchEvent('chat_resync_required', null);
          await vi.waitFor(() => expect(invoked('get_conversation')).toHaveLength(3));

          expect(service.tabs().size).toBe(1);
          expect(shownText(CARD_A)).toContain('Checking');
        });

        it('waits for the first restore to finish and then reads attach_chat again', async () => {
          answerWith([card(CARD_A, SESSION_A)], CARD_A);
          const resumed = createDeferred<void>();
          let resuming = false;
          const answer = mockTauri.invokeHandler;
          mockTauri.invokeHandler = async (cmd, args) => {
            if (cmd === 'resume_conversation') {
              resuming = true;
              await resumed.promise;
            }
            return answer(cmd, args);
          };
          await TestBed.inject(ProjectStateService).init();
          await service.init();
          await vi.waitFor(() => expect(resuming).toBe(true));
          const before = invoked('attach_chat').length;

          mockTauri.dispatchEvent('chat_resync_required', null);
          await new Promise((r) => setTimeout(r, 20));
          expect(invoked('attach_chat')).toHaveLength(before);

          resumed.resolve();
          await vi.waitFor(() => expect(invoked('attach_chat')).toHaveLength(before + 1));
          expect(service.tabs().size).toBe(1);
        });
      });
    });

    describe('card calls', () => {
      async function startFresh(): Promise<void> {
        answerWith([], null);
        await startApp();
        TestBed.tick();
        await vi.waitFor(() => expect(activations().length).toBeGreaterThan(0));
      }

      async function settle(): Promise<void> {
        TestBed.tick();
        await new Promise((r) => setTimeout(r, 0));
      }

      it('opens the first card and makes it active', async () => {
        await startFresh();

        expect(invoked('open_chat_card')).toEqual([
          { tabId: service.activeTabId(), project: 'test' },
        ]);
        expect(invoked('set_active_chat_card')).toEqual([{ tabId: service.activeTabId() }]);
        expect(invoked('save_open_cards')).toEqual([]);
      });

      it('opens a new card before it makes it active', async () => {
        await startFresh();
        const first = service.activeTabId();

        const second = await service.openTab('test');
        await settle();

        expect(openedCards()).toEqual([first, second]);
        expect(activations()).toEqual([first, second]);
        const order = calls.map((c) => c.cmd);
        expect(order.lastIndexOf('open_chat_card')).toBeLessThan(
          order.lastIndexOf('set_active_chat_card')
        );
      });

      it('saves a reorder of restored cards with every restored id', async () => {
        answerWith([card(CARD_A, SESSION_A), card(CARD_B, null), card(CARD_C, SESSION_B)], CARD_A);
        await startApp();

        service.moveTab(CARD_C, 0);
        await settle();

        expect(invoked('reorder_chat_cards')).toEqual([{ tabIds: [CARD_C, CARD_A, CARD_B] }]);
      });

      it('makes a card active when the active card changes', async () => {
        await startFresh();
        const first = service.activeTabId();
        await service.openTab('test');

        service.activateTab(first);
        await settle();

        expect(activations().at(-1)).toBe(first);
      });

      it('saves a reorder after the cards it moves are open', async () => {
        await startFresh();
        const first = service.activeTabId();
        const second = await service.openTab('test');

        service.moveTab(second, 0);
        await settle();

        expect(invoked('reorder_chat_cards')).toEqual([{ tabIds: [second, first] }]);
        const order = calls.map((c) => c.cmd);
        expect(order.lastIndexOf('open_chat_card')).toBeLessThan(
          order.lastIndexOf('reorder_chat_cards')
        );
      });

      it('leaves a card the module refused out of a saved order', async () => {
        await startFresh();
        const first = service.activeTabId();
        const answer = mockTauri.invokeHandler;
        let refused = '';
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'open_chat_card' && refused === '') {
            refused = (args as { tabId: string }).tabId;
            throw new Error('tab limit');
          }
          return answer(cmd, args);
        };
        const second = await service.openTab('test');
        await settle();
        const third = await service.openTab('test');
        await settle();
        expect(refused).toBe(second);

        service.moveTab(third, 0);
        await settle();

        expect(invoked('reorder_chat_cards')).toEqual([{ tabIds: [third, first] }]);
      });

      it('leaves a closed card out of a saved order', async () => {
        await startFresh();
        const first = service.activeTabId();
        const second = await service.openTab('test');
        const third = await service.openTab('test');
        await settle();

        await service.requestCloseTab(second);
        service.moveTab(third, 0);
        await settle();

        expect(invoked('reorder_chat_cards')).toEqual([{ tabIds: [third, first] }]);
      });

      it('saves the last order once when a tab moves twice', async () => {
        await startFresh();
        const first = service.activeTabId();
        const second = await service.openTab('test');
        const third = await service.openTab('test');

        service.moveTab(third, 0);
        service.moveTab(second, 0);
        await settle();

        expect(invoked('reorder_chat_cards')).toEqual([{ tabIds: [second, third, first] }]);
      });

      it('saves no order when a tab opens or stays in place', async () => {
        await startFresh();
        const first = service.activeTabId();
        await service.openTab('test');

        service.moveTab(first, 0);
        await settle();

        expect(invoked('reorder_chat_cards')).toEqual([]);
      });

      it('keeps working when saving a reorder fails', async () => {
        await startFresh();
        const first = service.activeTabId();
        const second = await service.openTab('test');
        const answer = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd, args) => {
          if (cmd === 'reorder_chat_cards') throw new Error('disk full');
          return answer(cmd, args);
        };

        service.moveTab(second, 0);
        await settle();
        service.activateTab(first);
        await settle();

        expect(activations().at(-1)).toBe(first);
      });

      it('calls nothing while the cards do not change', async () => {
        await startFresh();
        const before = calls.length;

        service.activateTab(service.activeTabId());
        await settle();

        expect(calls).toHaveLength(before);
      });

      it('opens a card while the default project has no provider', async () => {
        answerWith([], null);
        projectAnswers['test'] = { get_auth_status: () => NO_PROVIDER };

        await startApp();
        TestBed.tick();
        await vi.waitFor(() => expect(activations().length).toBeGreaterThan(0));
        const opened = await service.openTab('other');
        await settle();

        expect(TestBed.inject(ProjectStateService).status()).toBe('no_provider');
        expect(invoked('open_chat_card').at(-1)).toEqual({ tabId: opened, project: 'other' });
        expect(activations().at(-1)).toBe(opened);
      });

      it('opens no card while the saved cards are still coming back', async () => {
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

        expect(invoked('open_chat_card')).toEqual([]);
        expect(invoked('set_active_chat_card')).toEqual([]);
        resumed.resolve();
        await vi.waitFor(() => {
          TestBed.tick();
          expect(activations()).toEqual([CARD_A]);
        });
        expect(invoked('open_chat_card')).toEqual([]);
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
        const tab2 = await service.openTabInCurrentProject();
        await new Promise((r) => setTimeout(r, 0));
        const store2 = service.tabs().get(tab2)!;

        expect(store1.tabModel()).toBe('claude-haiku-4-5');
        expect(store2.tabModel()).toBeNull();
        expect(store2.pickedModel()).toBe('');
        expect(invokeSpy).toHaveBeenCalledWith('set_model_pin', {
          projectId: 'test',
          model: 'claude-haiku-4-5',
        });

        const projectState = TestBed.inject(ProjectStateService);
        projectState.setStatus('test', 'ready');
        invokeSpy.mockClear();
        await store2.startChatSession();
        const tab2Start = invokeSpy.mock.calls.find(([cmd]) => cmd === 'start_chat');
        expect(tab2Start?.[1]).toEqual({ project: 'test', tabId: tab2, model: DEFAULT_ALIAS });
      });

      it('the composer badge follows the active tab pick per tab', async () => {
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
          await service.openTabInCurrentProject();
          expect(service.tabs().size).toBe(size);
        }
        expect(service.canOpenTab()).toBe(false);

        await expect(service.openTabInCurrentProject()).rejects.toThrow();
        expect(service.tabs().size).toBe(MAX_CHAT_TABS);
      });

      it('activates the newly created tab', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();

        expect(tab2).not.toBe(tab1);
        expect(service.activeTabId()).toBe(tab2);
      });

      it('applies the remembered resume decider to the freshly created store', async () => {
        const decider = vi.fn(() => Promise.resolve('fresh' as const));
        service.setResumeDecider(decider);

        const tab2 = await service.openTabInCurrentProject();
        const store2 = service.tabs().get(tab2)!;

        expect((store2 as unknown as { _resumeDecider: unknown })._resumeDecider).toBe(decider);
      });

      it('leaves the freshly created store without a decider when none is registered', async () => {
        const tab2 = await service.openTabInCurrentProject();
        const store2 = service.tabs().get(tab2)!;

        expect((store2 as unknown as { _resumeDecider: unknown })._resumeDecider).toBeNull();
      });
    });

    describe('claimTab', () => {
      it('activates an open tab and returns its store', async () => {
        const tab1 = service.activeTabId();
        await service.openTabInCurrentProject();

        const store = service.claimTab(tab1);

        expect(service.activeTabId()).toBe(tab1);
        expect(store).toBe(service.tabs().get(tab1));
      });

      it('fails for a closed tab and leaves the active tab as it is', async () => {
        const tab2 = await service.openTabInCurrentProject();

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
        projectState.setStatus('test', 'ready');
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
        while (service.canOpenTab()) await service.openTabInCurrentProject();
        const active = service.activeTabId();
        service._setState({ messages: conversation });

        expect(service.newChatBlockedReason()).toBe(CHAT_TAB_LIMIT_NOTICE);
        await expect(service.openNewChat()).rejects.toThrow(CHAT_TAB_LIMIT_NOTICE);

        expect(service.tabs().size).toBe(MAX_CHAT_TABS);
        expect(service.activeTabId()).toBe(active);
        expect(service.messagesFromState()).toHaveLength(1);
      });

      it('refuses while no project is ready, opening no tab', async () => {
        TestBed.inject(ProjectStateService).setStatus('test', 'loading');

        expect(service.newChatBlockedReason()).toBe(NEW_CONVERSATION_BUSY);
        await expect(service.openNewChat()).rejects.toThrow(NEW_CONVERSATION_BUSY);
        expect(service.tabs().size).toBe(1);
      });
    });

    describe('closing a tab', () => {
      it('interrupts a streaming tab, invokes close_chat_tab, disposes it, and activates a neighbor', async () => {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
        const tab3 = await service.openTabInCurrentProject();

        await service.requestCloseTab(tab3);

        expect(service.activeTabId()).toBe(tab2);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab2]);
      });

      it('closing the active middle tab activates its right neighbor', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
        const tab3 = await service.openTabInCurrentProject();
        service.activateTab(tab2);

        await service.requestCloseTab(tab2);

        expect(service.activeTabId()).toBe(tab3);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab3]);
      });

      it('closing the active leftmost tab activates its right neighbor after a reorder', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
        const tab3 = await service.openTabInCurrentProject();
        service.moveTab(tab3, 0);
        service.activateTab(tab3);

        await service.requestCloseTab(tab3);

        expect(service.activeTabId()).toBe(tab1);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab2]);
      });

      it('removes the tab from the strip before the backend close answers', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        await service.openTabInCurrentProject();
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
        await service.openTabInCurrentProject();
        const tab3 = await service.openTabInCurrentProject();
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
        const opening = service.openTabInCurrentProject();
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(service.tabs().size).toBe(2);

        answerClose();
        await closing;
        const tab4 = await opening;

        expect(service.tabs().size).toBe(3);
        expect(service.activeTabId()).toBe(tab4);
      });

      it('holds a resume until the closing tab has left the backend registry', async () => {
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();

        await service.requestCloseTab(tab2);

        expect(service.closeRequest()).toBeNull();
        expect(service.tabs().has(tab2)).toBe(false);
        expect(service.activeTabId()).toBe(tab1);
      });

      it('waits for confirmation while a response is in progress and keeps the tab open', async () => {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        const tab1 = service.activeTabId();
        await service.openTabInCurrentProject();
        service.tabs().get(tab1)!.isStreaming = true;

        await service.requestCloseTab(tab1);

        expect(service.closeRequest()).toBe(tab1);
        expect(service.tabs().has(tab1)).toBe(true);
        expect(invokeSpy).not.toHaveBeenCalledWith('close_chat_tab', expect.anything());
        expect(invokeSpy).not.toHaveBeenCalledWith('stop_chat', expect.anything());
      });

      it('asks for an inactive working tab and closes that tab on confirmation, not the active one', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        await service.openTabInCurrentProject();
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
        const acme = await service.openTab('acme');
        service.tabs().get(acme)!.isStreaming = true;
        await service.requestCloseTab(acme);
        expect(service.closeRequest()).toBe(acme);
        mockTauri.invokeHandler = async (cmd: string) =>
          cmd === 'list_projects'
            ? { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' }
            : undefined;

        await TestBed.inject(ProjectStateService).removeProject('acme');
        await vi.waitFor(() => expect(service.tabs().has(acme)).toBe(false));

        expect(service.closeRequest()).toBeNull();
      });

      it('resumeConversation on a store of a closed tab is a no-op', async () => {
        const acme = await service.openTab('acme');
        const closed = service.tabs().get(acme)!;
        await service.requestCloseTab(acme);
        const calls: string[] = [];
        mockTauri.invokeHandler = async (cmd: string) => {
          calls.push(cmd);
          return undefined;
        };

        await closed.resumeConversation('sess-x');

        expect(calls).not.toContain('resume_conversation');
        expect(calls).not.toContain('get_conversation');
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

        const tab2 = await service.openTabInCurrentProject();
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(service.activeTabId()).toBe(tab2);
        expect(service.launchModel()).toBe('claude-opus-5-5[1m]');

        pin = 'claude-fable-5';
        expect(service.tabs().get(tab1)!.launchModel()).toBe('claude-opus-5-5[1m]');
        expect(service.tabs().get(tab2)!.launchModel()).toBe('claude-opus-5-5[1m]');

        const tab3 = await service.openTabInCurrentProject();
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

        const tab4 = await service.openTabInCurrentProject();
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(service.tabs().get(tab4)!.launchModel()).toBe(DEFAULT_ALIAS);
      });
    });

    describe('moveTab', () => {
      it('moves a tab to the given position and keeps the active tab', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
        const tab3 = await service.openTabInCurrentProject();

        service.moveTab(tab1, 2);

        expect(Array.from(service.tabs().keys())).toEqual([tab2, tab3, tab1]);
        expect(service.activeTabId()).toBe(tab3);
      });

      it('moves a tab leftwards', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
        const tab3 = await service.openTabInCurrentProject();

        service.moveTab(tab3, 0);

        expect(Array.from(service.tabs().keys())).toEqual([tab3, tab1, tab2]);
      });

      it('clamps an index past either end of the strip', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();

        service.moveTab(tab1, 99);
        expect(Array.from(service.tabs().keys())).toEqual([tab2, tab1]);

        service.moveTab(tab1, -5);
        expect(Array.from(service.tabs().keys())).toEqual([tab1, tab2]);
      });

      it('leaves the strip untouched for an unknown tab id or an unchanged position', async () => {
        const tab1 = service.activeTabId();
        await service.openTabInCurrentProject();
        const before = service.tabs();

        service.moveTab('does-not-exist', 0);
        service.moveTab(tab1, 0);

        expect(service.tabs()).toBe(before);
      });

      it('keeps every store bound to its own tab id', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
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
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        await service.openTabInCurrentProject();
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
        const tab2 = await service.openTabInCurrentProject();
        const store2 = service.tabs().get(tab2)!;
        (store2 as unknown as { _optimisticSessionId: string | null })._optimisticSessionId =
          'optimistic-session';
        service.activateTab(tab1);

        await service.openConversation('optimistic-session');

        expect(service.activeTabId()).toBe(tab2);
      });

      it('a busy sole tab opens a new tab and resumes there, because the tab bar is visible', async () => {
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
        const tab2 = await service.openTabInCurrentProject();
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
        const decider = vi.fn(() => Promise.resolve('fresh' as const));
        service.setResumeDecider(decider);
        const tab2 = await service.openTabInCurrentProject();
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
        const tab1 = service.activeTabId();
        const active = service.tabs().get(tab1)!;
        active.isStreaming = true;
        while (service.canOpenTab()) await service.openTabInCurrentProject();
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

      it('opens the resuming tab in the project of the list the session came from', async () => {
        const acme = await service.openTab('acme');
        const resql = await service.openTab('resql');
        mockTauri.invokeHandler = async (cmd: string) =>
          cmd === 'get_conversation' ? { session_id: 'from-acme-list', messages: [] } : undefined;
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        expect(service.activeTabId()).toBe(resql);

        await service.openConversation('from-acme-list', 'acme');

        const resumed = service.tabs().get(service.activeTabId())!;
        expect(resumed.project).toBe('acme');
        expect(service.activeTabId()).not.toBe(acme);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'from-acme-list', project: 'acme' })
        );
      });

      it('at cap: resumes in a tab of the list project, not in the active tab of another project', async () => {
        const acme = await service.openTab('acme');
        while (service.canOpenTab()) await service.openTab('resql');
        expect(service.activeTabProject()).toBe('resql');
        mockTauri.invokeHandler = async (cmd: string) =>
          cmd === 'get_conversation' ? { session_id: 'cap-acme', messages: [] } : undefined;
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('cap-acme', 'acme');

        expect(service.activeTabId()).toBe(acme);
        expect(invokeSpy).toHaveBeenCalledWith(
          'resume_conversation',
          expect.objectContaining({ sessionId: 'cap-acme', tabId: acme })
        );
      });

      it('at cap: shows the limit in the active tab when the list project has no tab', async () => {
        while (service.canOpenTab()) await service.openTab('resql');
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await service.openConversation('cap-nowhere', 'acme');

        const blocks = service
          .activeStore()
          .messagesFromState()
          .flatMap((m) => m.blocks);
        expect(blocks).toContainEqual({ type: 'error', content: CHAT_TAB_LIMIT_NOTICE });
        expect(service.tabs().size).toBe(MAX_CHAT_TABS);
        expect(invokeSpy.mock.calls.filter(([cmd]) => cmd === 'resume_conversation')).toHaveLength(
          0
        );
      });

      it('resumeConversation is an alias for openConversation', async () => {
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
        const store2 = service.tabs().get(tab2)!;
        store2.seedSessionId('via-alias');
        service.activateTab(tab1);

        await service.resumeConversation('via-alias');

        expect(service.activeTabId()).toBe(tab2);
      });
    });

    describe('restart-complete flags background tabs', () => {
      type RestartInternal = {
        notifyRestartBegin(project: string): Promise<void>;
      };

      async function fireRestart(projectState: ProjectStateService): Promise<void> {
        await (projectState as unknown as RestartInternal).notifyRestartBegin('test');
        projectState.notifyRestartComplete('test');
        await new Promise((r) => setTimeout(r, 0));
      }

      it('resumes a background tab with a session as well as the active tab', async () => {
        const projectState = TestBed.inject(ProjectStateService);
        await projectState.init();
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTab('test');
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
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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
        await service.init();
        const tab1 = service.activeTabId();
        const tab2 = await service.openTabInCurrentProject();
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

      describe('with tabs of two projects', () => {
        it('restart-complete of one project leaves the tabs of the other project alone', async () => {
          const { projectState, acmeStore, otherStore } = await twoProjects();
          const third = await service.openTab(acmeStore.project);
          const thirdStore = service.tabs().get(third)!;
          service.activateTab(acmeStore.tabId);
          thirdStore.seedSessionId('same-project-bg');
          otherStore.seedSessionId('other-project-bg');

          const invokeSpy = vi.spyOn(mockTauri, 'invoke');

          projectState.notifyRestartComplete(acmeStore.project);

          await vi.waitFor(() =>
            expect(invokeSpy).toHaveBeenCalledWith(
              'resume_conversation',
              expect.objectContaining({ sessionId: 'same-project-bg', tabId: third })
            )
          );
          expect(invokeSpy).not.toHaveBeenCalledWith(
            'resume_conversation',
            expect.objectContaining({ sessionId: 'other-project-bg' })
          );
          expect(otherStore.sessionEnded()).toBe(false);
        });

        it('restart-complete resumes the active tab only when it belongs to the restarted project', async () => {
          const { projectState, acmeStore, otherStore } = await twoProjects();
          const acmeResume = vi.spyOn(acmeStore, 'decideResumeAfterRestart');
          const otherResume = vi.spyOn(otherStore, 'decideResumeAfterRestart');

          projectState.notifyRestartComplete(otherStore.project);
          await new Promise((r) => setTimeout(r, 0));

          expect(acmeResume).not.toHaveBeenCalled();
          expect(otherResume).not.toHaveBeenCalled();

          projectState.notifyRestartComplete(acmeStore.project);
          await new Promise((r) => setTimeout(r, 0));

          expect(acmeResume).toHaveBeenCalledTimes(1);
        });

        it('restart-begin interrupts every tab of the restarted project, including background ones', async () => {
          const { projectState, acmeStore, otherStore } = await twoProjects();
          const third = await service.openTab(acmeStore.project);
          const thirdStore = service.tabs().get(third)!;
          const acmeInterrupt = vi.spyOn(acmeStore, 'interruptForRestart');
          const thirdInterrupt = vi.spyOn(thirdStore, 'interruptForRestart');
          const otherInterrupt = vi.spyOn(otherStore, 'interruptForRestart');

          await (projectState as unknown as RestartInternal).notifyRestartBegin(acmeStore.project);

          expect(acmeInterrupt).toHaveBeenCalledTimes(1);
          expect(thirdInterrupt).toHaveBeenCalledTimes(1);
          expect(otherInterrupt).not.toHaveBeenCalled();
        });

        it('an abandoned restart resumes the tabs of its project and no others', async () => {
          const { projectState, acmeStore, otherStore } = await twoProjects();
          const acmeResume = vi.spyOn(acmeStore, 'resumeAfterAbandonedRestart');
          const otherResume = vi.spyOn(otherStore, 'resumeAfterAbandonedRestart');

          for (const cb of (
            projectState as unknown as { restartAbandonedListeners: Array<(p: string) => void> }
          ).restartAbandonedListeners) {
            cb(otherStore.project);
          }

          expect(otherResume).toHaveBeenCalledTimes(1);
          expect(acmeResume).not.toHaveBeenCalled();
        });

        async function twoProjects() {
          const projectState = TestBed.inject(ProjectStateService);
          await projectState.init();
          await service.init();
          const acme = service.activeTabId();
          const other = await service.openTab('resql');
          service.activateTab(acme);
          const acmeStore = service.tabs().get(acme)!;
          const otherStore = service.tabs().get(other)!;
          return { projectState, acmeStore, otherStore };
        }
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
      TestBed.inject(ProjectStateService).setStatus('test', 'ready');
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

    it('ignores stream output of the replaced process while a session start is in flight', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      const pendingStart = createDeferred();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_chat') return pendingStart.promise;
        if (cmd === 'list_projects')
          return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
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
          notifyRestartBegin(project: string): Promise<void>;
        }
      ).notifyRestartBegin('test');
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
  });

  describe('model switch failures the backend reports on its own', () => {
    it('a switch the backend sent on its own and Claude Code refused shows in the composer of its tab', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();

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
      await service.init();
      const background = service.activeTabId();
      const active = await service.openTabInCurrentProject();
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
      await service.init();
      const background = service.activeTabId();
      const active = await service.openTabInCurrentProject();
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

    it('marks a background tab of another project with the event it raised', async () => {
      await twoTabs();
      const other = await service.openTab('acme');
      talk(other);
      await service.openTab('resql');
      window.dispatchEvent(new Event('focus'));

      sessionEvent(other, 'turn_finished', 'acme');
      TestBed.tick();

      expect(service.tabs().get(other)?.unseenEvent()).toBe('turn_finished');
    });

    it('activating the tab of another project selects its project and clears its mark in a focused window', async () => {
      await twoTabs();
      const other = await service.openTab('acme');
      talk(other);
      await service.openTab('resql');
      window.dispatchEvent(new Event('focus'));
      sessionEvent(other, 'turn_finished', 'acme');
      TestBed.tick();
      expect(service.tabs().get(other)?.unseenEvent()).toBe('turn_finished');

      service.activateTab(other);
      keepInView();

      expect(service.activeTabId()).toBe(other);
      expect(service.activeTabProject()).toBe('acme');
      expect(service.tabs().get(other)?.unseenEvent()).toBeNull();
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
      await service.init();
      const empty = service.activeTabId();
      await service.openTabInCurrentProject();

      sessionEvent(empty, 'session_error');
      TestBed.tick();

      expect(service.tabs().get(empty)?.unseenEvent()).toBeNull();
    });
  });

  describe('session title events', () => {
    async function twoTabs(): Promise<{ first: string; second: string }> {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await service.init();
      const first = service.activeTabId();
      const second = await service.openTabInCurrentProject();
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
  });

  describe('tabsByRecentUse', () => {
    it('lists the most recently active tab first and drops closed tabs', async () => {
      await service.init();
      const first = service.activeTabId();
      const second = await service.openTabInCurrentProject();
      const third = await service.openTabInCurrentProject();
      expect(service.tabsByRecentUse()).toEqual([third, second, first]);

      service.activateTab(first);
      expect(service.tabsByRecentUse()).toEqual([first, third, second]);

      await service.requestCloseTab(third);
      expect(service.tabsByRecentUse()).toEqual([first, second]);
    });

    it('lists a tab that was never active after the others', async () => {
      await service.init();
      const first = service.activeTabId();

      const opening = service.openTabInCurrentProject();
      const [, added] = Array.from(service.tabs().keys());
      expect(service.tabsByRecentUse()).toEqual([first, added]);

      await opening;
      expect(service.tabsByRecentUse()).toEqual([added, first]);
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

      projectState.forceUnconfigured('test');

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
      notifyRestartBegin(project: string): Promise<void>;
      notifyReady(): void;
    };
    type TokensInternal = {
      _lastContextTokens: number | null;
      _persistedContextTokens: number | null;
    };

    async function fireRestart(projectState: ProjectStateService): Promise<void> {
      await (projectState as unknown as RestartInternal).notifyRestartBegin('test');
      projectState.notifyRestartComplete('test');
      await new Promise((r) => setTimeout(r, 0));
    }

    let projectState: ProjectStateService;

    beforeEach(async () => {
      projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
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
      projectState.setStatus('test', 'ready');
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

      projectState.notifyRestartComplete('test');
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

    it('interrupts a streaming turn on restart-begin', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      service.isStreaming = true;
      await (projectState as unknown as RestartInternal).notifyRestartBegin('test');
      expect(invokeSpy).toHaveBeenCalledWith('stop_chat', { tabId: service.tabId });
      expect(service.isStreaming).toBe(false);
    });

    it('does not interrupt on restart-begin when not streaming', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      service.isStreaming = false;
      await (projectState as unknown as RestartInternal).notifyRestartBegin('test');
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
      projectState.setStatus('test', 'ready');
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
      projectState.setStatus('test', 'ready');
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
      projectState.setStatus('test', 'ready');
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

  describe('resumeConversation while a container restart runs', () => {
    let projectState: ProjectStateService;
    let calls: Array<{ cmd: string; sessionId?: unknown }>;
    let pendingRestart: Deferred<typeof APPLIED>;

    beforeEach(async () => {
      projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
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
  });
});
