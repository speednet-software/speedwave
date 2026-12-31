import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { SystemHealthService, HEALTH_REFRESH_INTERVAL_MS } from './system-health.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { HealthStoreService } from './health-store.service';
import { PendingChangesService } from './pending-changes.service';
import { ProjectStateService } from './project-state.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import type { SystemHealthReport } from '../models/health';
import { makeMockLogger } from '../testing/mock-logger';
import { makeProject, makeService, makeSystemHealth } from '../testing/health-report';
import { SETTLED_PENDING_CHANGES } from '../testing/pending-changes';

describe('SystemHealthService', () => {
  let service: SystemHealthService;
  let mockTauri: MockTauriService;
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

  describe('applied change from the organization', () => {
    it('keeps the fields of the report that carried them until dismissed', async () => {
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health'
          ? makeSystemHealth({ mdm_applied: ['access mode'] })
          : undefined;
      await service.refresh();
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health' ? makeSystemHealth() : undefined;
      await service.refresh();

      const store = TestBed.inject(HealthStoreService);
      expect(store.mdmApplied()).toEqual(['access mode']);

      store.dismissMdmApplied();
      expect(store.mdmApplied()).toEqual([]);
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

    it('reads the pending changes of the project again after an operation', async () => {
      const refresh = vi.spyOn(TestBed.inject(PendingChangesService), 'refresh');

      await service.restartProject('test');

      expect(refresh).toHaveBeenCalledWith('test');
    });

    it('reads the pending changes again also when the operation fails', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'restart_project') throw new Error('engine down');
        return cmd === 'get_system_health' ? makeSystemHealth() : undefined;
      };
      const refresh = vi.spyOn(TestBed.inject(PendingChangesService), 'refresh');

      await expect(service.restartProject('test')).rejects.toThrow('engine down');

      expect(refresh).toHaveBeenCalledWith('test');
    });

    it('marks a stopped project so that the next tab opened in it starts it', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      projectState['setStatus']('test', 'ready');

      await service.stopProject('test');

      expect(projectState.statusOf('test')).toBe('stopped');
    });

    it('leaves the start state alone when the stop fails', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      projectState['setStatus']('test', 'ready');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'stop_project') throw new Error('engine down');
        return cmd === 'get_system_health' ? makeSystemHealth() : undefined;
      };

      await expect(service.stopProject('test')).rejects.toThrow('engine down');

      expect(projectState.statusOf('test')).toBe('ready');
    });

    it.each(['startProject', 'restartProject'] as const)(
      '%s makes a stopped project ready again',
      async (operation) => {
        const projectState = TestBed.inject(ProjectStateService);
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_system_health') return makeSystemHealth();
          if (cmd === 'check_containers_running') return true;
          if (cmd === 'get_pending_changes') return SETTLED_PENDING_CHANGES;
          return cmd === 'get_provider_readiness' ? { status: 'ready' } : undefined;
        };
        projectState.markStopped('test');

        await service[operation]('test');

        expect(projectState.statusOf('test')).toBe('ready');
      }
    );

    it('starts no project that was never opened in a tab', async () => {
      const invoked = vi.spyOn(mockTauri, 'invoke');

      await service.startProject('test');

      expect(invoked).not.toHaveBeenCalledWith('start_containers', expect.anything());
      expect(TestBed.inject(ProjectStateService).statusOf('test')).toBe('loading');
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

    it('does not start a second read between a read ending and its queued follow-up', async () => {
      const gates = [deferred<SystemHealthReport>(), deferred<SystemHealthReport>()];
      let started = 0;
      let active = 0;
      let overlapped = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd !== 'get_system_health') return undefined;
        active += 1;
        overlapped ||= active > 1;
        const report = await gates[Math.min(started++, 1)].promise;
        active -= 1;
        return report;
      };

      const first = service.refresh();
      void first.then(() => service.refresh());
      const second = service.refresh();
      await vi.advanceTimersByTimeAsync(0);
      gates[0].resolve(makeSystemHealth());
      await vi.advanceTimersByTimeAsync(0);
      gates[1].resolve(makeSystemHealth({ read_error: 'later' }));
      await Promise.all([first, second]);
      await vi.advanceTimersByTimeAsync(0);

      expect(overlapped).toBe(false);
      expect(started).toBe(2);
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
