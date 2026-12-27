import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { SystemHealthService, HEALTH_REFRESH_INTERVAL_MS } from './system-health.service';
import { TauriService } from './tauri.service';
import { ProjectStateService } from './project-state.service';
import { LoggerService } from './logger.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import type { SystemHealthReport } from '../models/health';
import { makeMockLogger } from '../testing/mock-logger';
import { makeProject, makeService, makeSystemHealth } from '../testing/health-report';

describe('SystemHealthService', () => {
  let service: SystemHealthService;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;
  let mockLogger: ReturnType<typeof makeMockLogger>;

  beforeEach(() => {
    vi.useFakeTimers();
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_system_health') return makeSystemHealth();
      return undefined;
    };

    TestBed.configureTestingModule({
      providers: [
        SystemHealthService,
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
      ],
    });

    projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set('test');
    service = TestBed.inject(SystemHealthService);
  });

  afterEach(() => {
    service.ngOnDestroy();
    vi.useRealTimers();
  });

  describe('ensurePolling idempotence', () => {
    it('a second call does not start a second timer', async () => {
      const setIntervalSpy = vi.spyOn(globalThis, 'setInterval');

      await service.ensurePolling();
      await service.ensurePolling();
      await service.ensurePolling();

      expect(setIntervalSpy).toHaveBeenCalledTimes(1);
    });

    it('the initial fetch resolves and populates the signal', async () => {
      await service.ensurePolling();
      expect(service.health()).toEqual(makeSystemHealth());
    });

    it('the second call resolves without invoking get_system_health again', async () => {
      await service.ensurePolling();
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.ensurePolling();
      expect(spy).not.toHaveBeenCalled();
    });
  });

  describe('byte-identical snapshot dedupe', () => {
    it('does not re-write the signal when the report is unchanged', async () => {
      await service.ensurePolling();
      const first = service.health();

      await service.refresh();
      expect(service.health()).toBe(first);
    });

    it('writes a new snapshot when the report changes', async () => {
      await service.ensurePolling();
      const first = service.health();

      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health' ? makeSystemHealth({ read_error: 'engine down' }) : undefined;
      await service.refresh();

      expect(service.health()).not.toBe(first);
      expect(service.health()?.read_error).toBe('engine down');
    });
  });

  describe('report shape guard', () => {
    it('ignores a malformed report missing the vm/host keys', async () => {
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health'
          ? ({ garbage: true } as unknown as SystemHealthReport)
          : undefined;

      await service.refresh();

      expect(service.health()).toBeNull();
    });

    it('ignores a null report', async () => {
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health' ? (null as unknown as SystemHealthReport) : undefined;

      await service.refresh();

      expect(service.health()).toBeNull();
    });
  });

  describe('error handling', () => {
    it('keeps the previous snapshot and logs (debug) when get_system_health throws inside Tauri', async () => {
      mockTauri.runningInTauri = true;
      await service.ensurePolling();
      const prev = service.health();

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') throw new Error('vm down');
        return undefined;
      };
      await service.refresh();

      expect(service.health()).toBe(prev);
      expect(mockLogger.debug).toHaveBeenCalledWith(
        expect.stringContaining('get_system_health failed: Error: vm down')
      );
    });

    it('stays silent (no log) when get_system_health throws outside Tauri', async () => {
      mockTauri.runningInTauri = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') throw new Error('not in tauri');
        return undefined;
      };

      await service.refresh();

      expect(mockLogger.debug).not.toHaveBeenCalled();
    });
  });

  describe('stack operations', () => {
    function recordCommands(): { name: string; args: unknown }[] {
      const calls: { name: string; args: unknown }[] = [];
      mockTauri.invokeHandler = async (cmd: string, args?: unknown) => {
        if (cmd === 'get_system_health') return makeSystemHealth();
        calls.push({ name: cmd, args });
        return undefined;
      };
      return calls;
    }

    it('sends each operation to its command with the project and service', async () => {
      const calls = recordCommands();

      await service.restartService('test', 'claude');
      await service.stopService('test', 'mcp-hub');
      await service.startProject('test');
      await service.stopProject('test');
      await service.restartProject('test');

      expect(calls).toEqual([
        { name: 'restart_service', args: { project: 'test', service: 'claude' } },
        { name: 'stop_service', args: { project: 'test', service: 'mcp-hub' } },
        { name: 'start_project', args: { project: 'test' } },
        { name: 'stop_project', args: { project: 'test' } },
        { name: 'restart_project', args: { project: 'test' } },
      ]);
    });

    it('refreshes the report after an operation', async () => {
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health'
          ? makeSystemHealth({
              projects: [makeProject('test', { services: [makeService('claude')] })],
            })
          : undefined;

      await service.restartService('test', 'claude');

      expect(service.health()?.projects[0].services).toHaveLength(1);
    });

    it('refreshes the report and rethrows when an operation fails', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'stop_project') throw new Error('unknown project: test');
        return cmd === 'get_system_health' ? makeSystemHealth() : undefined;
      };

      await expect(service.stopProject('test')).rejects.toThrow('unknown project: test');

      expect(service.health()).toEqual(makeSystemHealth());
    });
  });

  describe('overlapping reads', () => {
    const deferred = <T>() => {
      let resolve!: (value: T) => void;
      const promise = new Promise<T>((r) => (resolve = r));
      return { promise, resolve };
    };

    it('runs one read at a time and collapses requests made meanwhile into one follow-up', async () => {
      const gates = [deferred<SystemHealthReport>(), deferred<SystemHealthReport>()];
      let started = 0;
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health' ? gates[started++].promise : undefined;

      const first = service.refresh();
      const second = service.refresh();
      const third = service.refresh();
      await vi.advanceTimersByTimeAsync(0);
      expect(started).toBe(1);

      gates[0].resolve(makeSystemHealth());
      await first;
      await vi.advanceTimersByTimeAsync(0);
      expect(started).toBe(2);

      gates[1].resolve(makeSystemHealth({ read_error: 'later' }));
      await Promise.all([second, third]);
      expect(started).toBe(2);
    });

    it('never lets an older response replace a newer one', async () => {
      const older = deferred<SystemHealthReport>();
      const newer = makeSystemHealth({ read_error: 'newer' });
      let started = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        started += 1;
        return cmd === 'get_system_health' && started === 1 ? older.promise : newer;
      };

      const first = service.refresh();
      const second = service.refresh();
      older.resolve(makeSystemHealth({ read_error: 'older' }));
      await Promise.all([first, second]);

      expect(service.health()?.read_error).toBe('newer');
    });

    it('lets a read after a failed one run', async () => {
      let started = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        started += 1;
        if (cmd === 'get_system_health' && started === 1) throw new Error('boom');
        return makeSystemHealth();
      };

      await service.refresh();
      await service.refresh();

      expect(started).toBe(2);
      expect(service.health()).toEqual(makeSystemHealth());
    });

    it('does not start a read per tick while one is still running', async () => {
      const gate = deferred<SystemHealthReport>();
      let started = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        started += 1;
        return cmd === 'get_system_health' ? gate.promise : undefined;
      };

      void service.ensurePolling();
      await vi.advanceTimersByTimeAsync(HEALTH_REFRESH_INTERVAL_MS * 3);
      expect(started).toBe(1);

      gate.resolve(makeSystemHealth());
      await vi.advanceTimersByTimeAsync(0);
      expect(started).toBe(2);
    });
  });

  describe('polling cadence', () => {
    it('refreshes on the interval', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.ensurePolling();
      const afterInitial = spy.mock.calls.filter((c) => c[0] === 'get_system_health').length;

      await vi.advanceTimersByTimeAsync(HEALTH_REFRESH_INTERVAL_MS);

      const afterTick = spy.mock.calls.filter((c) => c[0] === 'get_system_health').length;
      expect(afterTick).toBe(afterInitial + 1);
    });
  });

  describe('ngOnDestroy cleanup', () => {
    it('clears the timer so no further fetches occur', async () => {
      const clearSpy = vi.spyOn(globalThis, 'clearInterval');
      await service.ensurePolling();

      service.ngOnDestroy();

      expect(clearSpy).toHaveBeenCalled();

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await vi.advanceTimersByTimeAsync(HEALTH_REFRESH_INTERVAL_MS * 3);
      expect(invokeSpy).not.toHaveBeenCalled();
    });

    it('unsubscribes from project-settled so a settle no longer triggers a fetch', async () => {
      await service.ensurePolling();
      service.ngOnDestroy();

      const spy = vi.spyOn(mockTauri, 'invoke');
      expect(service['started']).toBe(false);
      expect(spy).not.toHaveBeenCalled();
    });

    it('allows ensurePolling to restart after destroy', async () => {
      await service.ensurePolling();
      service.ngOnDestroy();

      const setIntervalSpy = vi.spyOn(globalThis, 'setInterval');
      await service.ensurePolling();
      expect(setIntervalSpy).toHaveBeenCalledTimes(1);
    });
  });
});
