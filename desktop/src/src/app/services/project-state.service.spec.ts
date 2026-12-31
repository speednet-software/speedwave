import { describe, it, expect, vi, beforeEach } from 'vitest';
import { computed } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { ProjectStateService, unhealthySummary } from './project-state.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { MockTauriService, MOCK_BUNDLE_RECONCILE_DONE } from '../testing/mock-tauri.service';
import { createDeferred } from '../testing/deferred';
import { HealthStoreService } from './health-store.service';
import type { SystemHealthReport } from '../models/health';
import type { ApplyOutcome } from '../models/pending-changes';
import { makeProject, makeService, makeSystemHealth } from '../testing/health-report';
import { makeMockLogger } from '../testing/mock-logger';

const APPLIED: ApplyOutcome = { status: 'applied', applied: ['claude'], note: null };
const STALE: ApplyOutcome = { status: 'stale', applied: [], note: null };

describe('ProjectStateService', () => {
  let service: ProjectStateService;
  let mockTauri: MockTauriService;
  let mockLogger: ReturnType<typeof makeMockLogger>;

  beforeEach(() => {
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();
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
        case 'get_provider_readiness':
          return { status: 'ready' };
        case 'apply_pending_changes':
          return APPLIED;
        default:
          return undefined;
      }
    };

    TestBed.configureTestingModule({
      providers: [
        ProjectStateService,
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
      ],
    });
    service = TestBed.inject(ProjectStateService);
    service.bootProject.set('test');
  });

  describe('default and viewed project', () => {
    it('reads the default project from list_projects and views it', async () => {
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'list_projects'
          ? {
              projects: [
                { name: 'acme', dir: '/tmp/acme' },
                { name: 'resql', dir: '/tmp/resql' },
              ],
              default_project: 'resql',
            }
          : undefined;

      await service.init();

      expect(service.defaultProject()).toBe('resql');
    });

    it('makeDefault stores the default through set_default_project', async () => {
      await service.init();
      const invoked = vi.spyOn(mockTauri, 'invoke');
      const changed = vi.fn();
      service.onChange(changed);

      await service.makeDefault('other');

      expect(invoked).toHaveBeenCalledWith('set_default_project', { name: 'other' });
      expect(service.defaultProject()).toBe('other');
      expect(changed).toHaveBeenCalled();
    });

    it('reorder stores the order through reorder_projects and lists the projects in it', async () => {
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) =>
        cmd === 'list_projects'
          ? {
              projects: [
                { name: 'test', dir: '/tmp/test' },
                { name: 'other', dir: '/tmp/other' },
              ],
              default_project: 'test',
            }
          : handler(cmd, args);
      await service.init();
      const invoked = vi.spyOn(mockTauri, 'invoke');
      const changed = vi.fn();
      service.onChange(changed);

      await service.reorder(['other', 'test']);

      expect(invoked).toHaveBeenCalledWith('reorder_projects', { names: ['other', 'test'] });
      expect(service.projects().map((p) => p.name)).toEqual(['other', 'test']);
      expect(changed).toHaveBeenCalled();
    });

    it('reorder leaves the list as it was when the command fails', async () => {
      await service.init();
      const before = service.projects();
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'reorder_projects') throw new Error('order is stale');
        return handler(cmd, args);
      };

      await expect(service.reorder(['missing'])).rejects.toThrow('order is stale');

      expect(service.projects()).toBe(before);
    });

    it('makeDefault leaves the default as it was when the command fails', async () => {
      await service.init();
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'set_default_project') throw new Error('no such project');
        return handler(cmd, args);
      };

      await expect(service.makeDefault('missing')).rejects.toThrow('no such project');

      expect(service.defaultProject()).toBe('test');
    });
  });

  describe('listeners', () => {
    it('onChange runs on a change and no longer after it is unsubscribed', async () => {
      await service.init();
      const kept = vi.fn();
      const dropped = vi.fn();
      service.onChange(kept);
      const unsubscribe = service.onChange(dropped);
      unsubscribe();

      await service.makeDefault('other');

      expect(kept).toHaveBeenCalledTimes(1);
      expect(dropped).not.toHaveBeenCalled();
    });

    it('onProjectReady runs when a project becomes ready and no longer after it is unsubscribed', async () => {
      await service.init();
      const kept = vi.fn();
      const dropped = vi.fn();
      service.onProjectReady(kept);
      const unsubscribe = service.onProjectReady(dropped);
      unsubscribe();

      await service.ensureContainersRunning('test');

      expect(kept).toHaveBeenCalledWith('test');
      expect(dropped).not.toHaveBeenCalled();
    });
  });

  describe('per-project start state', () => {
    it('a project nothing started is loading', () => {
      expect(service.statusOf('never')).toBe('loading');
      expect(service.statusOf(null)).toBe('loading');
    });

    it('keeps the status of each project apart', () => {
      service['setStatus']('acme', 'starting');
      service['setStatus']('resql', 'ready');

      expect(service.statusOf('acme')).toBe('starting');
      expect(service.statusOf('resql')).toBe('ready');
    });

    it('records a failure per project with the step it failed at and clears it on a new status', () => {
      service['setStatus']('acme', 'starting');
      service.failStart('acme', 'boom');
      service['setStatus']('resql', 'ready');

      expect(service.statusOf('acme')).toBe('error');
      expect(service.startOf('acme')).toMatchObject({ error: 'boom', failedStep: 'starting' });
      expect(service.startOf('resql').error).toBe('');

      service['setStatus']('acme', 'loading');

      expect(service.startOf('acme').error).toBe('');
    });

    it('the shell status follows the boot project only', () => {
      service.bootProject.set('acme');
      service['setStatus']('acme', 'system_check');
      service['setStatus']('resql', 'ready');

      expect(service.status()).toBe('system_check');
    });

    it('a restart is tied to the project it runs for', async () => {
      await service.init();
      const seen: boolean[] = [];
      service.onRestartBegin(async (project) => {
        seen.push(service.restartsOf(project), service.restartsOf('other'));
      });

      await service.applyChanges('test', 'plan-1', true);

      expect(seen).toEqual([true, false]);
      expect(service.restartsOf('test')).toBe(false);
    });

    it('restart listeners receive the restarted project', async () => {
      await service.init();
      const begun = vi.fn(async () => undefined);
      const completed = vi.fn();
      service.onRestartBegin(begun);
      service.onRestartComplete(completed);

      await service.applyChanges('test', 'plan-1', true);

      expect(begun).toHaveBeenCalledWith('test');
      expect(completed).toHaveBeenCalledWith('test');
    });
  });

  describe('provider readiness', () => {
    let readiness: () => unknown;
    let stackRuns: boolean;

    beforeEach(() => {
      readiness = () => ({ status: 'ready' });
      stackRuns = true;
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        let answer: unknown;
        if (cmd === 'get_provider_readiness') answer = readiness();
        else if (cmd === 'check_containers_running') answer = stackRuns;
        else answer = await handler(cmd, args);
        return answer;
      };
    });

    it('a project without a configuration has no provider', async () => {
      readiness = () => ({ status: 'no_provider' });

      await service.init();

      expect(service.status()).toBe('no_provider');
    });

    it('a readiness that cannot be read at the start is an error with its message', async () => {
      readiness = () => {
        throw new Error('settings are unreadable');
      };

      await service.init();

      expect(service.status()).toBe('error');
      expect(service.error).toBe('settings are unreadable');
    });

    it('opens the chat as soon as the first configuration is saved', async () => {
      readiness = () => ({ status: 'no_provider' });
      await service.init();
      const ready = vi.fn();
      service.onProjectReady(ready);
      readiness = () => ({ status: 'ready' });

      await service.refreshReadiness('test');

      expect(service.status()).toBe('ready');
      expect(ready).toHaveBeenCalledExactlyOnceWith('test');
    });

    it('says that the stack is stopped when the first configuration is saved for it', async () => {
      readiness = () => ({ status: 'no_provider' });
      await service.init();
      readiness = () => ({ status: 'ready' });
      stackRuns = false;

      await service.refreshReadiness('test');

      expect(service.status()).toBe('error');
      expect(service.error).toBe('Containers are not running. Click Retry to start them.');
    });

    it('a saved change that waits for an apply leaves the chats of the project alone', async () => {
      await service.init();
      const changed = vi.fn();
      const ready = vi.fn();
      service.onChange(changed);
      service.onProjectReady(ready);
      const invoke = vi.spyOn(mockTauri, 'invoke');

      await service.refreshReadiness('test');

      expect(service.status()).toBe('ready');
      expect(changed).not.toHaveBeenCalled();
      expect(ready).not.toHaveBeenCalled();
      expect(invoke).not.toHaveBeenCalledWith('get_pending_changes', expect.anything());
    });

    it('a removed last configuration leaves the project without a provider', async () => {
      await service.init();
      readiness = () => ({ status: 'no_provider' });

      await service.refreshReadiness('test');

      expect(service.status()).toBe('no_provider');
    });

    it('a read that fails after a save leaves a ready project ready', async () => {
      await service.init();
      readiness = () => {
        throw new Error('settings are unreadable');
      };

      await service.refreshReadiness('test');

      expect(service.status()).toBe('ready');
    });

    it('leaves a project alone while it starts', async () => {
      service['setStatus']('test', 'starting');
      readiness = () => ({ status: 'no_provider' });

      await service.refreshReadiness('test');

      expect(service.status()).toBe('starting');
    });

    it('drops an answer that lands after a newer status', async () => {
      await service.init();
      const pending = createDeferred<unknown>();
      readiness = () => pending.promise;
      const refreshed = service.refreshReadiness('test');
      service.markStopped('test');

      pending.resolve({ status: 'no_provider' });
      await refreshed;

      expect(service.status()).toBe('stopped');
    });

    it('opens the chat once after an apply that brought the first provider', async () => {
      readiness = () => ({ status: 'no_provider' });
      await service.init();
      readiness = () => ({ status: 'ready' });
      const ready = vi.fn();
      const settled = vi.fn();
      service.onProjectReady(ready);
      service.onProjectSettled(settled);

      await service.applyChanges('test', 'plan-1', true);

      expect(service.status()).toBe('ready');
      expect(ready).toHaveBeenCalledTimes(1);
      expect(settled).toHaveBeenCalledTimes(1);
    });

    it('announces an apply that leaves the project without a provider as settled, not ready', async () => {
      readiness = () => ({ status: 'no_provider' });
      await service.init();
      const ready = vi.fn();
      const settled = vi.fn();
      service.onProjectReady(ready);
      service.onProjectSettled(settled);

      await service.applyChanges('test', 'plan-1', true);

      expect(service.status()).toBe('no_provider');
      expect(ready).not.toHaveBeenCalled();
      expect(settled).toHaveBeenCalledExactlyOnceWith('test');
    });
  });

  describe('init', () => {
    it('loads active project and sets status to ready', async () => {
      await service.init();

      expect(service.defaultProject()).toBe('test');
      expect(service.status()).toBe('ready');
    });

    it('is idempotent — second call is no-op', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.init();
      const firstCount = spy.mock.calls.length;
      await service.init();
      expect(spy.mock.calls.length).toBe(firstCount);
    });

    it('stays loading when Tauri is not available', async () => {
      mockTauri.invokeHandler = async () => {
        throw new Error('not in Tauri');
      };

      await service.init();

      expect(service.status()).toBe('loading');
    });

    it('registers listeners even when invoke fails', async () => {
      mockTauri.invokeHandler = async () => {
        throw new Error('not in Tauri');
      };
      await service.init();
      service['setStatus']('test', 'ready');

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'images_built',
        in_progress: true,
        last_error: null,
        pending_running_projects: [],
        applied_bundle_id: null,
      });

      expect(service.statusOf('test')).toBe('rebuilding');
    });

    it('sets status=error and logs when invoke fails INSIDE Tauri', async () => {
      mockTauri.runningInTauri = true;
      mockTauri.invokeHandler = async () => {
        throw new Error('list_projects boom');
      };

      await service.init();

      expect(service.status()).toBe('error');
      expect(service.error).toContain('list_projects boom');
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.stringContaining('init failed: list_projects boom')
      );
    });

    it('stays silent (no error status, no log) when invoke fails OUTSIDE Tauri', async () => {
      mockTauri.runningInTauri = false;
      mockTauri.invokeHandler = async () => {
        throw new Error('not in Tauri');
      };

      await service.init();

      expect(service.status()).toBe('loading');
      expect(mockLogger.error).not.toHaveBeenCalled();
    });
  });

  describe('ensureContainersRunning', () => {
    it('sets checking then ready when containers already running', async () => {
      await service.init();
      const statuses: string[] = [];
      service.onChange(() => statuses.push(service.status()));

      await service.ensureContainersRunning();

      expect(statuses).toContain('checking');
      expect(service.status()).toBe('ready');
    });

    it('sets checking then starting then ready when containers not running', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
            return undefined;
          case 'check_containers_running':
            return false;
          case 'start_containers':
            return undefined;
          case 'get_provider_readiness':
            return { status: 'ready' };
          default:
            return undefined;
        }
      };
      await service.init();
      service['setStatus']('test', 'ready');

      const statuses: string[] = [];
      service.onChange(() => statuses.push(service.status()));

      await service.ensureContainersRunning();

      expect(statuses).toContain('checking');
      expect(statuses).toContain('starting');
      expect(service.status()).toBe('ready');
    });

    it('sets error on failure', async () => {
      await service.init();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'run_system_check') return undefined;
        if (cmd === 'check_containers_running') throw new Error('connection refused');
        return undefined;
      };

      await service.ensureContainersRunning();

      expect(service.status()).toBe('error');
      expect(service.error).toContain('connection refused');
    });

    it('ensureStarted starts the stack of a project nothing started through start_containers', async () => {
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) =>
        cmd === 'check_containers_running' && args?.['project'] === 'other'
          ? false
          : handler(cmd, args);
      await service.init();
      const invoked = vi.spyOn(mockTauri, 'invoke');

      await service.ensureStarted('other');

      expect(invoked).toHaveBeenCalledWith('start_containers', { project: 'other' });
      expect(service.statusOf('other')).toBe('ready');
    });

    it('ensureStarted records a failed start for that project and leaves the others alone', async () => {
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (args?.['project'] !== 'other') return handler(cmd, args);
        if (cmd === 'check_containers_running') return false;
        if (cmd === 'start_containers') throw new Error('engine down');
        return handler(cmd, args);
      };
      await service.init();
      const failed = vi.fn();
      service.onProjectFailed(failed);

      await service.ensureStarted('other');

      expect(service.statusOf('other')).toBe('error');
      expect(service.startOf('other').error).toContain('engine down');
      expect(failed).toHaveBeenCalledWith(expect.stringContaining('engine down'), 'other');
      expect(service.statusOf('test')).toBe('ready');
    });

    it('does nothing without a boot project', async () => {
      service.bootProject.set(null);
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.ensureContainersRunning();

      expect(spy).not.toHaveBeenCalled();
      expect(service.status()).toBe('loading');
    });

    it('holds the overlay until every service of the project runs', async () => {
      let healthCalls = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_provider_readiness':
            return { status: 'ready' };
          case 'get_system_health':
            healthCalls += 1;
            return healthCalls < 3
              ? makeSystemHealth({
                  projects: [
                    makeProject('test', {
                      services: [
                        makeService('claude'),
                        makeService('mcp-hub', { state: 'exited' }),
                      ],
                    }),
                  ],
                })
              : makeSystemHealth();
          default:
            return undefined;
        }
      };
      service.healthGatePollMs = 1;
      await service.init();

      expect(service.status()).toBe('ready');
      expect(healthCalls).toBe(3);
    });

    it('sets error with an unhealthy summary when the health gate times out', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_provider_readiness':
            return { status: 'ready' };
          case 'get_system_health':
            return makeSystemHealth({ vm: { running: false, vm_type: 'Lima' } });
          default:
            return undefined;
        }
      };
      service.healthGatePollMs = 1;
      service.healthGateTimeoutMs = 5;
      await service.init();

      expect(service.status()).toBe('error');
      expect(service.error).toContain('System did not become healthy');
      expect(service.error).toContain('VM not running');
    });

    it('passes the health gate when get_system_health returns no report', async () => {
      await service.init();

      expect(service.status()).toBe('ready');
    });

    it('seeds the shared health store with the gate snapshot', async () => {
      const healthy = makeSystemHealth();
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_provider_readiness':
            return { status: 'ready' };
          case 'get_system_health':
            return healthy;
          default:
            return undefined;
        }
      };
      await service.init();

      expect(service.status()).toBe('ready');
      expect(TestBed.inject(HealthStoreService).health()).toEqual(healthy);
    });

    it('keeps polling through transient get_system_health failures', async () => {
      let healthCalls = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_provider_readiness':
            return { status: 'ready' };
          case 'get_system_health':
            healthCalls += 1;
            if (healthCalls === 1) throw new Error('probe boom');
            return makeSystemHealth();
          default:
            return undefined;
        }
      };
      service.healthGatePollMs = 1;
      await service.init();

      expect(service.status()).toBe('ready');
      expect(healthCalls).toBe(2);
    });

    it('sets system_check status during prereq phase', async () => {
      const statuses: string[] = [];
      service.onChange(() => statuses.push(service.status()));

      await service.ensureContainersRunning();

      expect(statuses).toContain('system_check');
    });

    it('sets check_failed when run_system_check throws', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'run_system_check') throw new Error('WSL2 is not available');
        return undefined;
      };

      await service.ensureContainersRunning();

      expect(service.status()).toBe('check_failed');
      expect(service.error).toContain('WSL2 is not available');
    });

    it('guard prevents reentry when status is system_check', async () => {
      await service.init();
      service['setStatus']('test', 'system_check');
      const spy = vi.spyOn(mockTauri, 'invoke');
      const callsBefore = spy.mock.calls.length;

      await service.ensureContainersRunning();

      expect(spy.mock.calls.length).toBe(callsBefore);
      expect(service.status()).toBe('system_check');
    });

    it('proceeds to checking after successful system check', async () => {
      const statuses: string[] = [];
      service.onChange(() => statuses.push(service.status()));

      await service.ensureContainersRunning();

      const systemCheckIdx = statuses.indexOf('system_check');
      const checkingIdx = statuses.indexOf('checking');
      expect(systemCheckIdx).toBeGreaterThanOrEqual(0);
      expect(checkingIdx).toBeGreaterThan(systemCheckIdx);
    });

    it('sets check_failed on security failure prefix', async () => {
      await service.init();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'run_system_check') return undefined;
        if (cmd === 'check_containers_running') throw 'System check failed: cap_drop ALL missing';
        return undefined;
      };

      await service.ensureContainersRunning();

      expect(service.status()).toBe('check_failed');
      expect(service.error).toContain('System check failed:');
    });

    it('sets dismissable error on runtime failure', async () => {
      await service.init();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'run_system_check') return undefined;
        if (cmd === 'check_containers_running') throw new Error('network timeout');
        return undefined;
      };

      await service.ensureContainersRunning();

      expect(service.status()).toBe('error');
      expect(service.error).toContain('network timeout');
    });
  });

  describe('reconcile status', () => {
    it('sets rebuilding when reconcile in_progress', async () => {
      await service.init();
      service['setStatus']('test', 'ready');

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'images_built',
        in_progress: true,
        last_error: null,
        pending_running_projects: [],
        applied_bundle_id: null,
      });

      expect(service.status()).toBe('rebuilding');
    });

    it('sets error when reconcile has last_error', async () => {
      await service.init();
      service['setStatus']('test', 'ready');

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'images_built',
        in_progress: false,
        last_error: 'Image rebuild failed',
        pending_running_projects: [],
        applied_bundle_id: null,
      });

      expect(service.status()).toBe('error');
      expect(service.error).toBe('Image rebuild failed');
    });

    it('triggers ensureContainersRunning when reconcile completes from rebuilding', async () => {
      await service.init();
      service['setStatus']('test', 'rebuilding');

      const spy = vi.spyOn(service, 'ensureContainersRunning').mockResolvedValue();

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'done',
        in_progress: false,
        last_error: null,
        pending_running_projects: [],
        applied_bundle_id: 'new-bundle',
      });

      expect(spy).toHaveBeenCalled();
      spy.mockRestore();
    });

    it('ignores reconcile events while the manual retry flow is in progress', async () => {
      await service.init();
      for (const active of ['loading', 'system_check'] as const) {
        service['setStatus']('test', active);
        mockTauri.dispatchEvent('bundle_reconcile_status', {
          phase: 'images_built',
          in_progress: true,
          last_error: null,
          pending_running_projects: [],
          applied_bundle_id: null,
        });
        expect(service.status()).toBe(active);
      }
    });

    it('keeps the blocking system check page when a reconcile failure arrives', async () => {
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'run_system_check')
          throw new Error('System check failed: WSL2 is not available');
        return base(cmd, args);
      };
      await service.init();

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'done',
        in_progress: false,
        last_error: 'Container engine did not answer the image check',
        pending_running_projects: [],
        applied_bundle_id: 'bundle',
      });

      expect(service.status()).toBe('check_failed');
      expect(service.error).toContain('System check failed: WSL2 is not available');
    });

    it('starts in rebuilding when init sees in_progress reconcile', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
          case 'get_bundle_reconcile_state':
            return {
              phase: 'pending',
              in_progress: true,
              last_error: null,
              pending_running_projects: [],
              applied_bundle_id: null,
            };
          default:
            return undefined;
        }
      };

      await service.init();

      expect(service.status()).toBe('rebuilding');
    });
  });

  describe('ensureContainersRunning error handling', () => {
    it('catches errors from ensureContainersRunning after reconcile done', async () => {
      await service.init();
      service['setStatus']('test', 'rebuilding');

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'run_system_check') return undefined;
        if (cmd === 'check_containers_running') throw new Error('check failed');
        return undefined;
      };

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'done',
        in_progress: false,
        last_error: null,
        pending_running_projects: [],
        applied_bundle_id: 'new-bundle',
      });

      await new Promise((r) => setTimeout(r, 20));
      expect(service.status()).toBe('error');
      expect(service.error).toContain('check failed');
    });

    it('clears error when retrying', async () => {
      service.bootProject.set('test');
      service.failStart('test', 'previous error');
      const statuses: string[] = [];
      service.onChange(() => statuses.push(service.status()));
      await service.ensureContainersRunning();
      expect(service.error).toBe('');
      expect(statuses[0]).toBe('system_check');
    });
  });

  describe('retry', () => {
    it('re-enters the bundle reconcile before restarting the container flow', async () => {
      service.bootProject.set('test');
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.retry();
      const names = spy.mock.calls.map((c) => c[0]);
      expect(names[0]).toBe('retry_bundle_reconcile');
      expect(names).toContain('run_system_check');
    });

    it('continues the container flow when the reconcile re-entry rejects', async () => {
      service.bootProject.set('test');
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'retry_bundle_reconcile') throw new Error('gate probe failed');
        return base(cmd, args);
      };
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.retry();
      expect(spy.mock.calls.map((c) => c[0])).toContain('run_system_check');
    });
  });

  describe('ensure re-entrancy', () => {
    it('runs a single container flow when re-entered from the rebuilding state', async () => {
      service.bootProject.set('test');
      const pendingCheck = createDeferred();
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'run_system_check') {
          await pendingCheck.promise;
          return undefined;
        }
        return base(cmd, args);
      };
      const spy = vi.spyOn(mockTauri, 'invoke');
      const first = service.ensureContainersRunning();
      await new Promise((r) => setTimeout(r, 0));
      service['setStatus']('test', 'rebuilding');
      const second = service.ensureContainersRunning();
      await new Promise((r) => setTimeout(r, 0));
      pendingCheck.resolve();
      await Promise.all([first, second]);
      expect(spy.mock.calls.filter((c) => c[0] === 'run_system_check')).toHaveLength(1);
    });
  });

  describe('addProject', () => {
    it('invokes the backend add_project command', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.addProject('beta', '/tmp/beta');
      expect(spy).toHaveBeenCalledWith('add_project', { name: 'beta', dir: '/tmp/beta' });
    });
  });

  describe('a stack that went down', () => {
    const RECONCILE_DONE = {
      phase: 'done',
      in_progress: false,
      last_error: null,
      pending_running_projects: [],
      applied_bundle_id: null,
    };

    function containersDown(): void {
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) =>
        cmd === 'check_containers_running' ? false : handler(cmd, args);
    }

    it('starts a removed project again when it is added back and a tab opens in it', async () => {
      await service.init();
      await service.ensureStarted('other');
      expect(service.statusOf('other')).toBe('ready');

      await service.removeProject('other');
      await service.addProject('other', '/tmp/other');
      containersDown();
      const invoked = vi.spyOn(mockTauri, 'invoke');

      await service.ensureStarted('other');

      expect(invoked).toHaveBeenCalledWith('start_containers', { project: 'other' });
      expect(service.statusOf('other')).toBe('ready');
    });

    it('leaves the start state alone when remove_project fails', async () => {
      await service.init();
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'remove_project') throw new Error('engine down');
        return handler(cmd, args);
      };

      await expect(service.removeProject('test')).rejects.toThrow('engine down');

      expect(service.statusOf('test')).toBe('ready');
    });

    it('starts a stopped project when a tab opens in it', async () => {
      await service.init();
      await service.ensureStarted('other');
      const changed = vi.fn();
      service.onChange(changed);

      service.markStopped('other');

      expect(service.statusOf('other')).toBe('stopped');
      expect(changed).toHaveBeenCalled();
      containersDown();
      const invoked = vi.spyOn(mockTauri, 'invoke');
      await service.ensureStarted('other');
      expect(invoked).toHaveBeenCalledWith('start_containers', { project: 'other' });
      expect(service.statusOf('other')).toBe('ready');
    });

    it('starts the stopped boot project again without the loading state that blocks the app', async () => {
      await service.init();

      service.markStopped('test');

      expect(service.status()).toBe('stopped');
      containersDown();
      const invoked = vi.spyOn(mockTauri, 'invoke');
      await service.ensureStarted('test');
      expect(invoked).toHaveBeenCalledWith('start_containers', { project: 'test' });
      expect(service.status()).toBe('ready');
    });

    it('leaves a ready project alone', async () => {
      await service.init();
      const invoked = vi.spyOn(mockTauri, 'invoke');

      await service.ensureStarted('test');

      expect(invoked).not.toHaveBeenCalled();
    });

    it('leaves a stopped project stopped through an image rebuild', async () => {
      await service.init();
      service.markStopped('test');
      const invoked = vi.spyOn(mockTauri, 'invoke');

      mockTauri.dispatchEvent('bundle_reconcile_status', { ...RECONCILE_DONE, in_progress: true });
      mockTauri.dispatchEvent('bundle_reconcile_status', RECONCILE_DONE);

      expect(service.statusOf('test')).toBe('stopped');
      expect(invoked).not.toHaveBeenCalled();
    });
  });

  describe('restart state', () => {
    beforeEach(async () => {
      await service.init();
    });

    it('reports a restart in flight to a computed reader', async () => {
      const readsRestarting = computed(() => service.restarting);
      const invoked = createDeferred<ApplyOutcome>();
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd, args) =>
        cmd === 'apply_pending_changes' ? invoked.promise : base(cmd, args);
      expect(readsRestarting()).toBe(false);

      const restart = service.applyChanges('test', 'plan-1', true);
      await vi.waitFor(() => {
        expect(readsRestarting()).toBe(true);
      });
      invoked.resolve(APPLIED);
      await restart;

      expect(readsRestarting()).toBe(false);
    });

    it('applyChanges invokes apply_pending_changes with the expected plan id', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.applyChanges('test', 'plan-1', true);

      expect(spy).toHaveBeenCalledWith('apply_pending_changes', {
        project: 'test',
        expected: 'plan-1',
      });
      expect(service.restarting).toBe(false);
      expect(service.restartError).toBe('');
    });

    it('applyChanges fires onRestartBegin before the Tauri invoke, and ready before restart-complete', async () => {
      const order: string[] = [];
      service.onRestartBegin(async () => {
        order.push('begin');
      });
      service.onProjectReady(() => {
        order.push('ready');
      });
      service.onRestartComplete(() => {
        order.push('complete');
      });
      vi.spyOn(mockTauri, 'invoke').mockImplementation(async (cmd: string) => {
        if (cmd === 'apply_pending_changes') order.push('invoke');
        return APPLIED as never;
      });

      await service.applyChanges('test', 'plan-1', true);

      expect(order.indexOf('begin')).toBeLessThan(order.indexOf('invoke'));
      expect(order.indexOf('ready')).toBeLessThan(order.indexOf('complete'));
    });

    it('applyChanges runs the restart-failed listeners only when the restart fails', async () => {
      const failed = vi.fn();
      const complete = vi.fn();
      service.onRestartFailed(failed);
      service.onRestartComplete(complete);

      await expect(service.applyChanges('test', 'plan-1', true)).resolves.toBe('applied');
      expect(failed).not.toHaveBeenCalled();

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose failed');
        return undefined;
      };
      await expect(service.applyChanges('test', 'plan-1', true)).resolves.toBe('failed');

      expect(failed).toHaveBeenCalledTimes(1);
      expect(complete).toHaveBeenCalledTimes(1);
    });

    it('an unsubscribed restart-failed listener is not run', async () => {
      const failed = vi.fn();
      const unsubscribe = service.onRestartFailed(failed);
      unsubscribe();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose failed');
        return undefined;
      };

      await expect(service.applyChanges('test', 'plan-1', true)).resolves.toBe('failed');

      expect(failed).not.toHaveBeenCalled();
    });

    it('applyChanges logs (not console) when invalidate_slash_cache fails but still succeeds', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'invalidate_slash_cache') throw new Error('cache gone');
        return cmd === 'apply_pending_changes' ? APPLIED : undefined;
      };

      await service.applyChanges('test', 'plan-1', true);

      expect(service.restartError).toBe('');
      expect(mockLogger.warn).toHaveBeenCalledWith(
        expect.stringContaining('invalidate_slash_cache failed: cache gone')
      );
    });

    it('applyChanges fires notifyChange at each state transition', async () => {
      const states: Array<{ restarting: boolean }> = [];
      service.onChange(() => {
        states.push({ restarting: service.restarting });
      });

      const pendingRestart = createDeferred<ApplyOutcome>();
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'apply_pending_changes') return pendingRestart.promise;
        return Promise.resolve(undefined);
      };

      const promise = service.applyChanges('test', 'plan-1', true);
      await new Promise((r) => setTimeout(r, 0));
      await new Promise((r) => setTimeout(r, 0));

      expect(states).toHaveLength(1);
      expect(states[0]).toEqual({ restarting: true });

      pendingRestart.resolve(APPLIED);
      await promise;

      expect(states).toHaveLength(2);
      expect(states[1]).toEqual({ restarting: false });
    });

    it('applyChanges reports a stale plan and runs the failed listeners, not the complete ones', async () => {
      const failed = vi.fn();
      const complete = vi.fn();
      const ready = vi.fn();
      service.onRestartFailed(failed);
      service.onRestartComplete(complete);
      service.onProjectReady(ready);
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_pending_changes' ? STALE : undefined;
      const spy = vi.spyOn(mockTauri, 'invoke');

      await expect(service.applyChanges('test', 'old-plan', true)).resolves.toBe('stale');

      expect(failed).toHaveBeenCalledTimes(1);
      expect(complete).not.toHaveBeenCalled();
      expect(ready).not.toHaveBeenCalled();
      expect(spy).not.toHaveBeenCalledWith('invalidate_slash_cache', expect.anything());
      expect(service.restartError).toBe('');
      expect(service.restarting).toBe(false);
    });

    it('applyChanges sets restartError on failure', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose failed');
        return undefined;
      };

      const outcome = await service.applyChanges('test', 'plan-1', true);

      expect(outcome).toBe('failed');
      expect(service.restartError).toBe('compose failed');
      expect(service.restarting).toBe(false);
    });

    it('restartInFlight exists only while a restart runs and settles after its complete listeners', async () => {
      const order: string[] = [];
      service.onRestartComplete(() => order.push('complete'));
      const pendingRestart = createDeferred<ApplyOutcome>();
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'apply_pending_changes') return pendingRestart.promise;
        return Promise.resolve(undefined);
      };
      expect(service.restartInFlight).toBeNull();

      const promise = service.applyChanges('test', 'plan-1', true);
      const inFlight = service.restartInFlight;
      expect(inFlight).not.toBeNull();
      void inFlight?.then(() => order.push('settled'));
      await new Promise((r) => setTimeout(r, 0));
      expect(order).toEqual([]);

      pendingRestart.resolve(APPLIED);
      await promise;
      await inFlight;

      expect(order).toEqual(['complete', 'settled']);
      expect(service.restartInFlight).toBeNull();
    });

    it('restartInFlight settles when the restart fails', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose failed');
        return undefined;
      };

      const promise = service.applyChanges('test', 'plan-1', true);
      const inFlight = service.restartInFlight;

      await expect(promise).resolves.toBe('failed');
      await expect(inFlight).resolves.toBeUndefined();
      expect(service.restartInFlight).toBeNull();
    });

    it('the restart-begin listeners run only for a plan that recreates claude', async () => {
      const begin = vi.fn().mockResolvedValue(undefined);
      service.onRestartBegin(begin);

      await service.applyChanges('test', 'plan-1', false);
      expect(begin).not.toHaveBeenCalled();

      await service.applyChanges('test', 'plan-1', true);
      expect(begin).toHaveBeenCalledTimes(1);
    });

    it('the restart-complete listeners run only when claude was recreated', async () => {
      const complete = vi.fn();
      service.onRestartComplete(complete);
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_pending_changes'
          ? { status: 'applied', applied: ['proxy'], note: null }
          : undefined;

      await service.applyChanges('test', 'plan-1', false);
      expect(complete).not.toHaveBeenCalled();

      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_pending_changes' ? APPLIED : undefined;
      await service.applyChanges('test', 'plan-1', true);
      expect(complete).toHaveBeenCalledTimes(1);
    });

    it('a turn interrupted for a stale plan or an apply that left claude alone is handed back', async () => {
      const abandoned = vi.fn();
      service.onRestartAbandoned(abandoned);

      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_pending_changes' ? STALE : undefined;
      await service.applyChanges('test', 'old', true);
      expect(abandoned).toHaveBeenCalledTimes(1);

      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_pending_changes'
          ? { status: 'applied', applied: ['proxy'], note: null }
          : undefined;
      await service.applyChanges('test', 'plan-1', true);
      expect(abandoned).toHaveBeenCalledTimes(2);

      await service.applyChanges('test', 'plan-1', false);
      expect(abandoned).toHaveBeenCalledTimes(2);
    });

    it('a failed apply does not hand the turn back', async () => {
      const abandoned = vi.fn();
      service.onRestartAbandoned(abandoned);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose failed');
        return undefined;
      };

      await service.applyChanges('test', 'plan-1', true);

      expect(abandoned).not.toHaveBeenCalled();
    });

    it('restartInFlight stays null for a restart that never started', async () => {
      service.restarting = true;

      await expect(service.applyChanges('test', 'plan-1', true)).resolves.toBe('skipped');

      expect(service.restartInFlight).toBeNull();
    });

    it('applyChanges separates a restart it ran from one it never started', async () => {
      await expect(service.applyChanges('test', 'plan-1', true)).resolves.toBe('applied');

      service.restarting = true;
      await expect(service.applyChanges('test', 'plan-1', true)).resolves.toBe('skipped');

      service.restarting = false;
      service.bootProject.set(null);
      await expect(service.applyChanges(null, 'plan-1', true)).resolves.toBe('skipped');
    });

    it('applyChanges recovers after previous failure', async () => {
      let shouldFail = true;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') {
          if (shouldFail) throw new Error('first attempt failed');
          return APPLIED;
        }
        return undefined;
      };

      await service.applyChanges('test', 'plan-1', true);
      expect(service.restartError).toBe('first attempt failed');

      shouldFail = false;
      await service.applyChanges('test', 'plan-1', true);
      expect(service.restartError).toBe('');
    });

    it('applyChanges is no-op when already restarting', async () => {
      service.restarting = true;
      const spy = vi.spyOn(mockTauri, 'invoke');
      const callsBefore = spy.mock.calls.length;

      await service.applyChanges('test', 'plan-1', true);

      expect(spy.mock.calls.length).toBe(callsBefore);
    });

    it('applyChanges is no-op when no active project', async () => {
      service.bootProject.set(null);
      const spy = vi.spyOn(mockTauri, 'invoke');
      const callsBefore = spy.mock.calls.length;

      await service.applyChanges(null, 'plan-1', true);

      expect(spy.mock.calls.length).toBe(callsBefore);
    });

    it('applyChanges invalidates the slash cache and fires onProjectReady + onProjectSettled on success', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      const readyCallback = vi.fn();
      const settledCallback = vi.fn();
      service.onProjectReady(readyCallback);
      service.onProjectSettled(settledCallback);

      await service.applyChanges('test', 'plan-1', true);

      expect(spy).toHaveBeenCalledWith('invalidate_slash_cache', { projectId: 'test' });
      expect(readyCallback).toHaveBeenCalled();
      expect(settledCallback).toHaveBeenCalled();
    });

    it('applyChanges does not invalidate slash cache or fire ready/settled when restart fails', async () => {
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'apply_pending_changes') {
          return Promise.reject(new Error('boom'));
        }
        return Promise.resolve(undefined);
      };
      const spy = vi.spyOn(mockTauri, 'invoke');
      const readyCallback = vi.fn();
      const settledCallback = vi.fn();
      service.onProjectReady(readyCallback);
      service.onProjectSettled(settledCallback);

      await service.applyChanges('test', 'plan-1', true);

      expect(service.restartError).toBe('boom');
      expect(spy).not.toHaveBeenCalledWith('invalidate_slash_cache', expect.anything());
      expect(readyCallback).not.toHaveBeenCalled();
      expect(settledCallback).not.toHaveBeenCalled();
    });

    it('applyChanges still fires onProjectReady when invalidate_slash_cache itself fails', async () => {
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'invalidate_slash_cache') {
          return Promise.reject(new Error('cache error'));
        }
        return Promise.resolve(cmd === 'apply_pending_changes' ? APPLIED : undefined);
      };
      const readyCallback = vi.fn();
      const settledCallback = vi.fn();
      service.onProjectReady(readyCallback);
      service.onProjectSettled(settledCallback);

      await service.applyChanges('test', 'plan-1', true);

      expect(service.restartError).toBe('');
      expect(readyCallback).toHaveBeenCalled();
      expect(settledCallback).toHaveBeenCalled();
    });

    it('awaits onRestartBegin callbacks before restarting containers', async () => {
      const order: string[] = [];
      service.onRestartBegin(async () => {
        await Promise.resolve();
        order.push('begin');
      });
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') order.push('restart');
        return undefined;
      };
      service.bootProject.set('p');
      await service.applyChanges('p', 'plan-1', true);
      expect(order).toEqual(['begin', 'restart']);
    });

    it('a rejecting onRestartBegin callback does not block the restart', async () => {
      const order: string[] = [];
      service.onRestartBegin(async () => {
        throw new Error('hook failed');
      });
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') order.push('restart');
        return undefined;
      };
      service.bootProject.set('p');
      await service.applyChanges('p', 'plan-1', true);
      expect(order).toEqual(['restart']);
    });
  });

  describe('health gate acceptance', () => {
    const gateWith = async (report: SystemHealthReport): Promise<void> => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'check_containers_running':
            return true;
          case 'get_provider_readiness':
            return { status: 'ready' };
          case 'get_system_health':
            return report;
          default:
            return undefined;
        }
      };
      service.healthGatePollMs = 1;
      service.healthGateTimeoutMs = 5;
      await service.init();
    };

    it('passes when every service of the project runs', async () => {
      await gateWith(makeSystemHealth());

      expect(service.status()).toBe('ready');
    });

    it('waits while a service has no container', async () => {
      await gateWith(
        makeSystemHealth({
          projects: [
            makeProject('test', {
              services: [makeService('claude'), makeService('mcp-hub', { state: 'not_created' })],
            }),
          ],
        })
      );

      expect(service.status()).toBe('error');
      expect(service.error).toContain('mcp-hub');
    });

    it('waits for a project the report does not list', async () => {
      await gateWith(makeSystemHealth({ projects: [makeProject('other')] }));

      expect(service.status()).toBe('error');
      expect(service.error).toContain('project has no containers');
    });

    it('does not accept a report whose read failed', async () => {
      await gateWith(makeSystemHealth({ read_error: 'engine not answering' }));

      expect(service.status()).toBe('error');
      expect(service.error).toContain('stacks unreadable: engine not answering');
    });
  });

  describe('unhealthySummary', () => {
    it('reports unavailable status for a null report', () => {
      expect(unhealthySummary(null, 'test')).toContain('health status unavailable');
    });

    it('lists the failing subsystems', () => {
      const msg = unhealthySummary(
        makeSystemHealth({
          vm: { running: false, vm_type: 'Lima' },
          read_error: 'engine down',
          projects: [
            makeProject('test', {
              services: [makeService('claude', { state: 'exited' }), makeService('mcp-hub')],
            }),
          ],
        }),
        'test'
      );

      expect(msg).toContain('VM not running');
      expect(msg).toContain('stacks unreadable: engine down');
      expect(msg).toContain('services not running: claude');
      expect(msg).not.toContain('mcp-hub');
    });

    it('names a project without containers', () => {
      expect(unhealthySummary(makeSystemHealth({ projects: [] }), 'test')).toContain(
        'project has no containers'
      );
    });

    it('falls back to unknown reason when nothing looks wrong', () => {
      expect(unhealthySummary(makeSystemHealth(), 'test')).toContain('unknown reason');
    });
  });
});
