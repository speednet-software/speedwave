import { TestBed } from '@angular/core/testing';
import { ClaudeControlService } from './claude-control.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { makeMockLogger } from '../testing/mock-logger';
import {
  CLAUDE_SESSION_INFO_EVENT,
  type ClaudeContextUsage,
  type ClaudePlanUsage,
  type ClaudeSessionInfo,
  type ClaudeSessionInfoState,
} from '../models/claude-control';

const INFO: ClaudeSessionInfo = {
  models: [
    {
      value: 'default',
      resolved_model: 'claude-opus-5[1m]',
      display_name: 'Default (recommended)',
      description: 'Opus 5 with 1M context',
      supports_effort: true,
      supported_effort_levels: ['low', 'medium', 'high', 'xhigh', 'max'],
    },
  ],
  account: { subscription_type: 'Claude Max', api_provider: 'firstParty' },
};

const USAGE: ClaudePlanUsage = {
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

const CONTEXT: ClaudeContextUsage = {
  model: 'claude-opus-5[1m]',
  total_tokens: 46_567,
  max_tokens: 1_000_000,
  percentage: 5,
  categories: [{ name: 'System prompt', tokens: 3_902 }],
};

describe('ClaudeControlService', () => {
  let mockTauri: MockTauriService;
  let logger: ReturnType<typeof makeMockLogger>;

  function createService(): ClaudeControlService {
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: logger },
      ],
    });
    return TestBed.inject(ClaudeControlService);
  }

  async function awaitListener(): Promise<void> {
    for (let i = 0; i < 20 && !mockTauri.listenHandlers[CLAUDE_SESSION_INFO_EVENT]; i++) {
      await Promise.resolve();
    }
  }

  function emit(tabId: string, status: ClaudeSessionInfoState): void {
    mockTauri.dispatchEvent(CLAUDE_SESSION_INFO_EVENT, { project: 'acme', tab_id: tabId, status });
  }

  beforeEach(() => {
    mockTauri = new MockTauriService();
    logger = makeMockLogger();
  });

  it('keeps an event that arrives while a pull runs, over the older state the pull read', async () => {
    let answer: (status: ClaudeSessionInfoState) => void = () => undefined;
    mockTauri.invokeHandler = (cmd: string) =>
      cmd === 'get_chat_session_info'
        ? new Promise((resolve) => (answer = resolve))
        : Promise.resolve(undefined);
    const service = createService();
    await awaitListener();

    const pulling = service.refreshSessionInfo('acme', 'p');
    emit('p', { state: 'ready', info: INFO });
    answer({ state: 'pending' });
    await pulling;

    expect(service.sessionInfoState('p')).toEqual({ state: 'ready', info: INFO });
  });

  it('applies a pull when only another tab reported meanwhile', async () => {
    let answer: (status: ClaudeSessionInfoState) => void = () => undefined;
    mockTauri.invokeHandler = (cmd: string) =>
      cmd === 'get_chat_session_info'
        ? new Promise((resolve) => (answer = resolve))
        : Promise.resolve(undefined);
    const service = createService();
    await awaitListener();

    const pulling = service.refreshSessionInfo('acme', 'p');
    emit('q', { state: 'pending' });
    answer({ state: 'ready', info: INFO });
    await pulling;

    expect(service.sessionInfoState('p')).toEqual({ state: 'ready', info: INFO });
    expect(service.sessionInfoState('q')).toEqual({ state: 'pending' });
  });

  it('reports unavailable for a tab it has heard nothing about', async () => {
    const service = createService();
    await awaitListener();

    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'unavailable' });
  });

  it('stores the ready state pushed by the backend', async () => {
    const service = createService();
    await awaitListener();

    emit('tab-1', { state: 'ready', info: INFO });

    expect(service.sessionInfoState('tab-1').state).toBe('ready');
    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'ready', info: INFO });
  });

  it('keeps each tab of a project on its own state', async () => {
    const service = createService();
    await awaitListener();

    emit('tab-1', { state: 'ready', info: INFO });
    emit('tab-2', { state: 'pending' });

    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'ready', info: INFO });
    expect(service.sessionInfoState('tab-2')).toEqual({ state: 'pending' });
  });

  it('invalidates the ready list while a new session is pending', async () => {
    const service = createService();
    await awaitListener();

    emit('tab-1', { state: 'ready', info: INFO });
    emit('tab-1', { state: 'pending' });

    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'pending' });
  });

  it('drops the ready list when the new session reports unavailable', async () => {
    const service = createService();
    await awaitListener();

    emit('tab-1', { state: 'ready', info: INFO });
    emit('tab-1', { state: 'unavailable' });

    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'unavailable' });
  });

  it('pulls the state for a consumer created after the event', async () => {
    const calls: Array<Record<string, unknown> | undefined> = [];
    mockTauri.invokeHandler = async (cmd, args) => {
      if (cmd !== 'get_chat_session_info') return undefined;
      calls.push(args);
      return { state: 'ready', info: INFO };
    };
    const service = createService();

    await service.refreshSessionInfo('acme', 'tab-1');

    expect(calls).toEqual([{ project: 'acme', tabId: 'tab-1' }]);
    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'ready', info: INFO });
  });

  it('leaves the state alone when the pull fails', async () => {
    mockTauri.invokeHandler = async () => {
      throw new Error('chat session is busy');
    };
    const service = createService();
    await awaitListener();
    emit('tab-1', { state: 'ready', info: INFO });

    await service.refreshSessionInfo('acme', 'tab-1');

    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'ready', info: INFO });
    expect(logger.debug).toHaveBeenCalledWith('get_chat_session_info failed: chat session is busy');
  });

  it('returns the plan usage the tab reports', async () => {
    const calls: Array<Record<string, unknown> | undefined> = [];
    mockTauri.invokeHandler = async (cmd, args) => {
      if (cmd !== 'get_plan_usage') return undefined;
      calls.push(args);
      return USAGE;
    };
    const service = createService();

    expect(await service.planUsage('acme', 'tab-1')).toEqual(USAGE);
    expect(calls).toEqual([{ project: 'acme', tabId: 'tab-1' }]);
  });

  it('degrades plan usage to null on any failure', async () => {
    mockTauri.invokeHandler = async () => {
      throw 'control request timed out';
    };
    const service = createService();

    expect(await service.planUsage('acme', 'tab-1')).toBeNull();
    expect(logger.debug).toHaveBeenCalledWith('get_plan_usage failed: control request timed out');
  });

  it('returns the context usage of the tab', async () => {
    const calls: Array<Record<string, unknown> | undefined> = [];
    mockTauri.invokeHandler = async (cmd, args) => {
      if (cmd !== 'get_context_usage') return undefined;
      calls.push(args);
      return CONTEXT;
    };
    const service = createService();

    expect(await service.contextUsage('acme', 'tab-1')).toEqual(CONTEXT);
    expect(calls).toEqual([{ project: 'acme', tabId: 'tab-1' }]);
  });

  it('degrades context usage to null on any failure', async () => {
    mockTauri.invokeHandler = async () => {
      throw new Error('no chat session for this project');
    };
    const service = createService();

    expect(await service.contextUsage('acme', 'tab-1')).toBeNull();
  });

  it('stays usable when the event subscription fails', async () => {
    mockTauri.listen = async () => {
      throw new Error('not running inside Tauri');
    };
    mockTauri.invokeHandler = async (cmd) => (cmd === 'get_plan_usage' ? USAGE : undefined);
    const service = createService();
    await Promise.resolve();

    expect(service.sessionInfoState('tab-1')).toEqual({ state: 'unavailable' });
    expect(await service.planUsage('acme', 'tab-1')).toEqual(USAGE);
  });
});
