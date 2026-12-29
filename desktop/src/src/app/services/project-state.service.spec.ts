import { describe, it, expect, vi, beforeEach } from 'vitest';
import { computed } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import {
  ProjectStateService,
  unhealthySummary,
  authStatusToProjectStatus,
  type AuthStatusResponse,
} from './project-state.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { MockTauriService, MOCK_BUNDLE_RECONCILE_DONE } from '../testing/mock-tauri.service';
import { createDeferred } from '../testing/deferred';
import { HealthStoreService } from './health-store.service';
import type { SystemHealthReport } from '../models/health';
import type { ApplyOutcome, PendingChanges } from '../models/pending-changes';
import { makeProject, makeService, makeSystemHealth } from '../testing/health-report';
import { makeMockLogger } from '../testing/mock-logger';

const APPLIED: ApplyOutcome = { status: 'applied', applied: ['claude'], note: null };
const STALE: ApplyOutcome = { status: 'stale', applied: [], note: null };

function planOf(running: boolean, providerWaits: boolean): PendingChanges {
  const changes = providerWaits
    ? [
        { service: 'claude', input: 'LLM provider' },
        { service: 'proxy', input: 'LLM provider keys' },
      ]
    : [];
  return {
    plan: {
      id: 'plan-1',
      stack_running: running,
      note: null,
      services: [
        { service: 'claude', restart_needed: providerWaits ? { reason: 'changed' } : null },
        { service: 'proxy', restart_needed: providerWaits ? { reason: 'changed' } : null },
      ],
      changes,
      provider_pending: providerWaits,
    },
    last_apply_error: null,
  };
}

describe('ProjectStateService', () => {
  let service: ProjectStateService;
  let mockTauri: MockTauriService;
  let mockLogger: ReturnType<typeof makeMockLogger>;
  let pendingChanges: PendingChanges;

  beforeEach(() => {
    pendingChanges = planOf(true, false);
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();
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
          return pendingChanges;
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
  });

  describe('chat status from the backend', () => {
    it('is apply_required at startup when the running claude lacks the saved provider', async () => {
      pendingChanges = planOf(true, true);

      await service.init();

      expect(service.status()).toBe('apply_required');
    });

    it('is ready at startup when the provider is applied', async () => {
      await service.init();

      expect(service.status()).toBe('ready');
    });

    it('shows the stopped stack message without an Error prefix at startup', async () => {
      pendingChanges = planOf(false, false);

      await service.init();

      expect(service.status()).toBe('error');
      expect(service.error).toBe('Containers are not running. Click Retry to start them.');
    });

    it('shows the stopped stack message without an Error prefix after a switch', async () => {
      await service.init();
      pendingChanges = planOf(false, false);

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'test' });
      await vi.waitFor(() => expect(service.status()).toBe('error'));

      expect(service.error).toBe('Containers are not running. Click Retry to start them.');
    });

    it('does not fire ready for a project that waits for apply after a switch', async () => {
      await service.init();
      pendingChanges = planOf(true, true);
      const readyCb = vi.fn();
      service.onProjectReady(readyCb);

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'test' });
      await vi.waitFor(() => expect(service.status()).toBe('apply_required'));

      expect(readyCb).not.toHaveBeenCalled();
    });
  });

  describe('init', () => {
    it('loads active project and sets status to ready', async () => {
      await service.init();

      expect(service.activeProject()).toBe('test');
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

      mockTauri.dispatchEvent('project_switch_started', { project: 'new' });
      expect(service.status()).toBe('switching');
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

    it('reaches ready for a non-anthropic provider with no anthropic auth (needs_anthropic_auth=false)', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: false,
              needs_anthropic_auth: false,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();

      await service.ensureContainersRunning();

      expect(service.status()).toBe('ready');
    });

    it('ensureContainersRunning sets no_provider when provider_configured=false (logout)', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: true,
              oauth_authenticated: true,
              needs_anthropic_auth: false,
              provider_configured: false,
            };
          default:
            return undefined;
        }
      };
      await service.init();

      await service.ensureContainersRunning();

      expect(service.status()).toBe('no_provider');
    });

    it('still requires anthropic auth when needs_anthropic_auth=true and neither credential present', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: false,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();

      await service.ensureContainersRunning();

      expect(service.status()).toBe('auth_required');
    });

    it('sets checking then starting then ready when containers not running', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
            return undefined;
          case 'check_containers_running':
            return false;
          case 'start_containers':
            return undefined;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: true,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();
      service.status.set('ready');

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

    it('sets error when no active project', async () => {
      service.activeProject.set(null);

      await service.ensureContainersRunning();

      expect(service.status()).toBe('error');
      expect(service.error).toContain('No active project');
    });

    it('holds the overlay until every service of the project runs', async () => {
      let healthCalls = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: true,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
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
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: true,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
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
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: true,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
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
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: true,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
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
      await service.init();
      const statuses: string[] = [];
      service.onChange(() => statuses.push(service.status()));

      await service.ensureContainersRunning();

      expect(statuses).toContain('system_check');
    });

    it('sets check_failed when run_system_check throws', async () => {
      await service.init();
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
      service.status.set('system_check');
      const spy = vi.spyOn(mockTauri, 'invoke');
      const callsBefore = spy.mock.calls.length;

      await service.ensureContainersRunning();

      expect(spy.mock.calls.length).toBe(callsBefore);
      expect(service.status()).toBe('system_check');
    });

    it('proceeds to checking after successful system check', async () => {
      await service.init();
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
      service.status.set('ready');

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
      service.status.set('ready');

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
      service.status.set('rebuilding');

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
        service.status.set(active);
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
      await service.init();
      service.status.set('check_failed');
      service.error = 'System check failed: WSL2 is not available';

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'done',
        in_progress: false,
        last_error: 'Container engine did not answer the image check',
        pending_running_projects: [],
        applied_bundle_id: 'bundle',
      });

      expect(service.status()).toBe('check_failed');
      expect(service.error).toBe('System check failed: WSL2 is not available');
    });

    it('ignores reconcile events during switching', async () => {
      await service.init();
      mockTauri.dispatchEvent('project_switch_started', { project: 'new' });
      expect(service.status()).toBe('switching');

      mockTauri.dispatchEvent('bundle_reconcile_status', {
        phase: 'images_built',
        in_progress: true,
        last_error: null,
        pending_running_projects: [],
        applied_bundle_id: null,
      });

      expect(service.status()).toBe('switching');
    });

    it('starts in rebuilding when init sees in_progress reconcile', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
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

  describe('event handling', () => {
    beforeEach(async () => {
      await service.init();
    });

    it('project_switch_started sets switching state', () => {
      mockTauri.dispatchEvent('project_switch_started', { project: 'new-project' });

      expect(service.status()).toBe('switching');
      expect(service.targetProject).toBe('new-project');
      expect(service.error).toBe('');
    });

    it('project_switch_succeeded sets ready state', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        if (cmd === 'get_auth_status') {
          return {
            api_key_configured: false,
            oauth_authenticated: true,
            needs_anthropic_auth: true,
            provider_configured: true,
          };
        }
        return undefined;
      };
      mockTauri.dispatchEvent('project_switch_started', { project: 'new-project' });
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'new-project' });
      await new Promise((r) => setTimeout(r, 0));

      expect(service.status()).toBe('ready');
      expect(service.activeProject()).toBe('new-project');
      expect(service.targetProject).toBeNull();
      expect(service.error).toBe('');
    });

    it('project_switch_succeeded resolves no_provider when the project has no LLM provider', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_auth_status') {
          return {
            api_key_configured: false,
            oauth_authenticated: false,
            needs_anthropic_auth: false,
            provider_configured: false,
          };
        }
        return undefined;
      };
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'fresh-project' });
      await new Promise((r) => setTimeout(r, 0));

      expect(service.status()).toBe('no_provider');
    });

    it('project_switch_succeeded sets error state when get_auth_status throws', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_auth_status') throw new Error('container not ready');
        return undefined;
      };
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'p' });
      await new Promise((r) => setTimeout(r, 0));

      expect(service.status()).toBe('error');
      expect(service.error).toBe('container not ready');
    });

    it('project_switch_succeeded auth failure fires onProjectFailed + onProjectSettled (parity with other error paths)', async () => {
      const failed = vi.fn();
      const settled = vi.fn();
      service.onProjectFailed(failed);
      service.onProjectSettled(settled);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_auth_status') throw new Error('container not ready');
        return undefined;
      };

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'p' });
      await new Promise((r) => setTimeout(r, 0));

      expect(service.status()).toBe('error');
      expect(failed).toHaveBeenCalledWith(expect.stringContaining('container not ready'));
      expect(settled).toHaveBeenCalledTimes(1);
    });

    it('project_switch_succeeded honors the backend status discriminant over contradictory flags', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_auth_status') {
          return {
            status: 'no_provider',
            api_key_configured: true,
            oauth_authenticated: true,
            needs_anthropic_auth: false,
            provider_configured: true,
          };
        }
        return undefined;
      };
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'p' });
      await new Promise((r) => setTimeout(r, 0));

      expect(service.status()).toBe('no_provider');
    });

    it('project_switch_failed sets error state with rollback', () => {
      mockTauri.dispatchEvent('project_switch_started', { project: 'new-project' });
      mockTauri.dispatchEvent('project_switch_failed', {
        project: 'old-project',
        error: 'container crash',
      });

      expect(service.status()).toBe('error');
      expect(service.activeProject()).toBe('old-project');
      expect(service.targetProject).toBeNull();
      expect(service.error).toBe('container crash');
    });

    it('project_switch_failed handles null rollback project', () => {
      mockTauri.dispatchEvent('project_switch_failed', {
        project: null,
        error: 'no previous project',
      });

      expect(service.status()).toBe('error');
      expect(service.activeProject()).toBeNull();
    });
  });

  describe('onChange', () => {
    it('notifies on every state transition', async () => {
      await service.init();
      const cb = vi.fn();
      service.onChange(cb);

      mockTauri.dispatchEvent('project_switch_started', { project: 'p' });
      expect(cb).toHaveBeenCalledTimes(1);

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'p' });
      await new Promise((r) => setTimeout(r, 0));
      expect(cb).toHaveBeenCalledTimes(3);
    });

    it('returns working unsubscribe function', async () => {
      await service.init();
      const cb = vi.fn();
      const unsub = service.onChange(cb);
      unsub();

      mockTauri.dispatchEvent('project_switch_started', { project: 'p' });
      expect(cb).not.toHaveBeenCalled();
    });
  });

  describe('onProjectReady', () => {
    it('fires only on succeeded, not on started or failed', async () => {
      await service.init();
      const cb = vi.fn();
      service.onProjectReady(cb);

      mockTauri.dispatchEvent('project_switch_started', { project: 'p' });
      expect(cb).not.toHaveBeenCalled();

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'p' });
      await new Promise((r) => setTimeout(r, 0));
      expect(cb).toHaveBeenCalledTimes(1);
    });

    it('returns working unsubscribe', async () => {
      await service.init();
      const cb = vi.fn();
      const unsub = service.onProjectReady(cb);
      unsub();

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'p' });
      await new Promise((r) => setTimeout(r, 0));
      expect(cb).not.toHaveBeenCalled();
    });
  });

  describe('onProjectFailed', () => {
    it('fires with error string on failure', async () => {
      await service.init();
      const cb = vi.fn();
      service.onProjectFailed(cb);

      mockTauri.dispatchEvent('project_switch_failed', {
        project: 'old',
        error: 'boom',
      });
      expect(cb).toHaveBeenCalledWith('boom');
    });
  });

  describe('onProjectSettled', () => {
    it('fires on both succeeded and failed', async () => {
      await service.init();
      const cb = vi.fn();
      service.onProjectSettled(cb);

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'p' });
      await new Promise((r) => setTimeout(r, 0));
      expect(cb).toHaveBeenCalledTimes(1);

      mockTauri.dispatchEvent('project_switch_failed', {
        project: 'p',
        error: 'fail',
      });
      expect(cb).toHaveBeenCalledTimes(2);
    });
  });

  describe('dismissError', () => {
    it('derives the status again when containers are running', async () => {
      service.status.set('error');
      service.activeProject.set('test');
      service.error = 'some error';
      await service.dismissError();
      expect(service.status()).toBe('ready');
      expect(service.error).toBe('');
    });

    it('updates error when containers are not running', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'check_containers_running') return false;
        return undefined;
      };
      service.status.set('error');
      service.error = 'old error';
      service.activeProject.set('test');
      await service.dismissError();
      expect(service.error).toContain('Containers are not running');
    });

    it('keeps the error when the container check fails', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'check_containers_running') throw new Error('timeout');
        return undefined;
      };
      service.status.set('error');
      service.activeProject.set('test');
      service.error = 'some error';
      await service.dismissError();
      expect(service.status()).toBe('error');
      expect(service.error).toBe('some error');
    });

    it('does not open the chat when the running containers lack the saved provider', async () => {
      pendingChanges = planOf(true, true);
      service.status.set('error');
      service.activeProject.set('test');
      await service.dismissError();
      expect(service.status()).toBe('apply_required');
    });
  });

  describe('ensureContainersRunning error handling', () => {
    it('catches errors from ensureContainersRunning after reconcile done', async () => {
      await service.init();
      service.status.set('rebuilding');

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
      service.activeProject.set('test');
      service.error = 'previous error';
      const statuses: string[] = [];
      service.onChange(() => statuses.push(service.status()));
      await service.ensureContainersRunning();
      expect(service.error).toBe('');
      expect(statuses[0]).toBe('system_check');
    });
  });

  describe('retry', () => {
    it('re-enters the bundle reconcile before restarting the container flow', async () => {
      service.activeProject.set('test');
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.retry();
      const names = spy.mock.calls.map((c) => c[0]);
      expect(names[0]).toBe('retry_bundle_reconcile');
      expect(names).toContain('run_system_check');
    });

    it('continues the container flow when the reconcile re-entry rejects', async () => {
      service.activeProject.set('test');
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
      service.activeProject.set('test');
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
      service.status.set('rebuilding');
      const second = service.ensureContainersRunning();
      await new Promise((r) => setTimeout(r, 0));
      pendingCheck.resolve();
      await Promise.all([first, second]);
      expect(spy.mock.calls.filter((c) => c[0] === 'run_system_check')).toHaveLength(1);
    });
  });

  describe('switchProject', () => {
    it('invokes the backend switch_project command', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.switchProject('alpha');
      expect(spy).toHaveBeenCalledWith('switch_project', { name: 'alpha' });
    });
  });

  describe('addProject', () => {
    it('invokes the backend add_project command', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      await service.addProject('beta', '/tmp/beta');
      expect(spy).toHaveBeenCalledWith('add_project', { name: 'beta', dir: '/tmp/beta' });
    });
  });

  describe('auth gate', () => {
    it('transitions to auth_required when Claude is not authenticated', async () => {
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
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: false,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();
      expect(service.status()).toBe('auth_required');
    });

    it('transitions to ready when OAuth is authenticated', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: true,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();
      expect(service.status()).toBe('ready');
    });

    it('transitions to ready when API key is configured', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: true,
              oauth_authenticated: false,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();
      expect(service.status()).toBe('ready');
    });

    it('sets error when get_auth_status throws', async () => {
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
          case 'get_auth_status':
            throw new Error('container not ready');
          default:
            return undefined;
        }
      };
      await service.init();
      expect(service.status()).toBe('error');
    });

    it('retryAuth transitions to ready when auth succeeds', async () => {
      let authed = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: authed,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();
      expect(service.status()).toBe('auth_required');

      authed = true;
      await service.retryAuth();
      expect(service.status()).toBe('ready');
    });

    it('retryAuth sets error (NOT auth_required) and logs when the auth check throws', async () => {
      service.activeProject.set('test');
      service.status.set('auth_required');
      const failed = vi.fn();
      const settled = vi.fn();
      service.onProjectFailed(failed);
      service.onProjectSettled(settled);

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_auth_status') throw new Error('connection refused');
        return undefined;
      };

      await service.retryAuth();

      expect(service.status()).toBe('error');
      expect(service.error).toContain('connection refused');
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.stringContaining('retryAuth check failed: connection refused')
      );
      expect(failed).toHaveBeenCalledWith(expect.stringContaining('connection refused'));
      expect(settled).toHaveBeenCalled();
    });

    it('retryAuth sets auth_required when no auth configured', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: false,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      service.activeProject.set('test');
      service.status.set('ready');

      await service.retryAuth();
      expect(service.status()).toBe('auth_required');
    });

    it('retryAuth sets no_provider when provider_configured=false', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: false,
              needs_anthropic_auth: true,
              provider_configured: false,
            };
          default:
            return undefined;
        }
      };
      service.activeProject.set('test');
      service.status.set('ready');

      await service.retryAuth();
      expect(service.status()).toBe('no_provider');
    });

    describe('retryAuth across a project switch', () => {
      let releaseAuthCheck: (outcome: { auth?: unknown; error?: Error }) => void;

      beforeEach(async () => {
        let holdAuthCheck = false;
        mockTauri.invokeHandler = async (cmd: string) => {
          switch (cmd) {
            case 'list_projects':
              return {
                projects: [
                  { name: 'signed-out', dir: '/tmp/a' },
                  { name: 'routed', dir: '/tmp/b' },
                ],
                active_project: 'signed-out',
              };
            case 'get_bundle_reconcile_state':
              return MOCK_BUNDLE_RECONCILE_DONE;
            case 'run_system_check':
              return undefined;
            case 'check_containers_running':
              return true;
            case 'get_auth_status':
              if (!holdAuthCheck) {
                return {
                  api_key_configured: false,
                  oauth_authenticated: false,
                  needs_anthropic_auth: true,
                  provider_configured: true,
                };
              }
              return new Promise((resolve, reject) => {
                releaseAuthCheck = ({ auth, error }) => (error ? reject(error) : resolve(auth));
              });
            default:
              return undefined;
          }
        };
        await service.init();
        expect(service.status()).toBe('auth_required');
        holdAuthCheck = true;
      });

      it('drops an auth_required result that lands after the switch started', async () => {
        const retry = service.retryAuth();
        mockTauri.dispatchEvent('project_switch_started', { project: 'routed' });
        releaseAuthCheck({
          auth: {
            api_key_configured: false,
            oauth_authenticated: false,
            needs_anthropic_auth: true,
            provider_configured: true,
          },
        });
        await retry;

        expect(service.status()).toBe('switching');
      });

      it('drops a failed check that lands after the switch started', async () => {
        const failed = vi.fn();
        service.onProjectFailed(failed);
        const retry = service.retryAuth();
        mockTauri.dispatchEvent('project_switch_started', { project: 'routed' });
        releaseAuthCheck({ error: new Error('container gone') });
        await retry;

        expect(service.status()).toBe('switching');
        expect(service.error).toBe('');
        expect(failed).not.toHaveBeenCalled();
      });

      it('still applies the result when no switch started', async () => {
        const retry = service.retryAuth();
        releaseAuthCheck({
          auth: {
            api_key_configured: false,
            oauth_authenticated: false,
            needs_anthropic_auth: true,
            provider_configured: false,
          },
        });
        await retry;

        expect(service.status()).toBe('no_provider');
      });
    });

    it('applyAuthStatus sets ready when auth is valid', async () => {
      service.activeProject.set('test');
      service.status.set('auth_required');
      await service.applyAuthStatus({
        api_key_configured: true,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('ready');
    });

    it('applyAuthStatus sets auth_required when no auth (from a pre-ready state)', async () => {
      service.status.set('starting');
      await service.applyAuthStatus({
        api_key_configured: false,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('auth_required');
    });

    it('applyAuthStatus never downgrades a live ready session', async () => {
      for (const auth of [
        {
          api_key_configured: true,
          oauth_authenticated: true,
          needs_anthropic_auth: false,
          provider_configured: false,
        },
        {
          api_key_configured: false,
          oauth_authenticated: false,
          needs_anthropic_auth: true,
          provider_configured: true,
        },
      ]) {
        service.status.set('ready');
        const cb = vi.fn();
        service.onChange(cb);
        await service.applyAuthStatus(auth);
        expect(service.status()).toBe('ready');
        expect(cb).not.toHaveBeenCalled();
      }
    });

    it('applyAuthStatus does not downgrade ready to ready', async () => {
      service.status.set('ready');
      const cb = vi.fn();
      service.onChange(cb);
      await service.applyAuthStatus({
        api_key_configured: true,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('ready');
      expect(cb).not.toHaveBeenCalled();
    });

    it('applyAuthStatus does not re-notify when already auth_required', async () => {
      service.status.set('auth_required');
      const cb = vi.fn();
      service.onChange(cb);
      await service.applyAuthStatus({
        api_key_configured: false,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('auth_required');
      expect(cb).not.toHaveBeenCalled();
    });

    it('applyAuthStatus does not re-notify when already no_provider', async () => {
      service.status.set('no_provider');
      const cb = vi.fn();
      service.onChange(cb);
      await service.applyAuthStatus({
        api_key_configured: false,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: false,
      });
      expect(service.status()).toBe('no_provider');
      expect(cb).not.toHaveBeenCalled();
    });

    it('applyAuthStatus notifies once when one pre-ready state replaces another', async () => {
      service.status.set('no_provider');
      const cb = vi.fn();
      service.onChange(cb);
      await service.applyAuthStatus({
        api_key_configured: false,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('auth_required');
      expect(cb).toHaveBeenCalledTimes(1);
    });

    it('applyAuthStatus sets no_provider when provider_configured=false', async () => {
      service.status.set('starting');
      await service.applyAuthStatus({
        api_key_configured: true,
        oauth_authenticated: true,
        needs_anthropic_auth: false,
        provider_configured: false,
      });
      expect(service.status()).toBe('no_provider');
    });

    it('applyAuthStatus recovers no_provider to ready once a provider is configured', async () => {
      service.activeProject.set('test');
      service.status.set('no_provider');
      await service.applyAuthStatus({
        api_key_configured: true,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('ready');
    });

    it('applyAuthStatus never-downgrade guard also holds for discriminant payloads', async () => {
      for (const status of ['no_provider', 'auth_required'] as const) {
        service.status.set('ready');
        const cb = vi.fn();
        service.onChange(cb);
        await service.applyAuthStatus({
          status,
          api_key_configured: false,
          oauth_authenticated: false,
          needs_anthropic_auth: true,
          provider_configured: status !== 'no_provider',
        });
        expect(service.status()).toBe('ready');
        expect(cb).not.toHaveBeenCalled();
      }
    });

    it('applyAuthStatus promotes no_provider to ready from a discriminant payload', async () => {
      service.activeProject.set('test');
      service.status.set('no_provider');
      await service.applyAuthStatus({
        status: 'ready',
        api_key_configured: false,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('ready');
    });

    it('ensureContainersRunning honors status=ready despite provider_configured=false', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              status: 'ready',
              api_key_configured: false,
              oauth_authenticated: false,
              needs_anthropic_auth: true,
              provider_configured: false,
            };
          default:
            return undefined;
        }
      };
      await service.init();

      expect(service.status()).toBe('ready');
    });

    it('ensureContainersRunning honors status=no_provider despite provider_configured=true', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
          case 'get_bundle_reconcile_state':
            return MOCK_BUNDLE_RECONCILE_DONE;
          case 'run_system_check':
          case 'start_containers':
            return undefined;
          case 'check_containers_running':
            return true;
          case 'get_auth_status':
            return {
              status: 'no_provider',
              api_key_configured: true,
              oauth_authenticated: true,
              needs_anthropic_auth: false,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      await service.init();

      expect(service.status()).toBe('no_provider');
    });

    it('forceUnconfigured downgrades a live ready session (deliberate logout)', () => {
      service.status.set('ready');
      const cb = vi.fn();
      service.onChange(cb);
      service.forceUnconfigured();
      expect(service.status()).toBe('no_provider');
      expect(cb).toHaveBeenCalled();
    });

    it('forceUnconfigured sets no_provider from any pre-ready status', () => {
      for (const status of ['auth_required', 'starting', 'checking'] as const) {
        service.status.set(status);
        service.forceUnconfigured();
        expect(service.status()).toBe('no_provider');
      }
    });

    it('forceUnconfigured is idempotent (no_provider to no_provider still notifies)', () => {
      service.status.set('no_provider');
      const cb = vi.fn();
      service.onChange(cb);
      service.forceUnconfigured();
      expect(service.status()).toBe('no_provider');
      expect(cb).toHaveBeenCalled();
    });

    it('does not fire onProjectReady for auth_required', async () => {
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
          case 'get_auth_status':
            return {
              api_key_configured: false,
              oauth_authenticated: false,
              needs_anthropic_auth: true,
              provider_configured: true,
            };
          default:
            return undefined;
        }
      };
      const cb = vi.fn();
      service.onProjectReady(cb);
      await service.init();
      expect(service.status()).toBe('auth_required');
      expect(cb).not.toHaveBeenCalled();
    });

    it('applyAuthStatus with oauth_sign_in saved_unverified leaves status untouched and fires no listeners', async () => {
      for (const status of ['auth_required', 'no_provider', 'ready', 'starting'] as const) {
        service.status.set(status);
        const changeCb = vi.fn();
        const readyCb = vi.fn();
        service.onChange(changeCb);
        service.onProjectReady(readyCb);
        await service.applyAuthStatus({
          status: 'auth_required',
          oauth_sign_in: 'saved_unverified',
          api_key_configured: false,
          oauth_authenticated: false,
          needs_anthropic_auth: true,
          provider_configured: true,
        });
        expect(service.status()).toBe(status);
        expect(changeCb).not.toHaveBeenCalled();
        expect(readyCb).not.toHaveBeenCalled();
      }
    });

    it('applyAuthStatus promotes auth_required to ready with oauth_sign_in verified', async () => {
      service.activeProject.set('test');
      service.status.set('auth_required');
      await service.applyAuthStatus({
        status: 'ready',
        oauth_sign_in: 'verified',
        api_key_configured: false,
        oauth_authenticated: true,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('ready');
    });

    it('applyAuthStatus moves no_provider to auth_required with oauth_sign_in none', async () => {
      service.status.set('no_provider');
      await service.applyAuthStatus({
        status: 'auth_required',
        oauth_sign_in: 'none',
        api_key_configured: false,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      expect(service.status()).toBe('auth_required');
    });

    describe('first provider on a running stack', () => {
      const READY_AUTH: AuthStatusResponse = {
        status: 'ready',
        api_key_configured: true,
        oauth_authenticated: false,
        needs_anthropic_auth: false,
        provider_configured: true,
      };

      beforeEach(async () => {
        await service.init();
      });

      it('blocks the chat until apply when claude and proxy wait for the provider', async () => {
        service.status.set('no_provider');
        pendingChanges = planOf(true, true);
        const readyCb = vi.fn();
        const settledCb = vi.fn();
        service.onProjectReady(readyCb);
        service.onProjectSettled(settledCb);

        await service.applyAuthStatus(READY_AUTH);

        expect(service.status()).toBe('apply_required');
        expect(readyCb).not.toHaveBeenCalled();
        expect(settledCb).toHaveBeenCalledTimes(1);
      });

      it('blocks the chat after an Anthropic sign-in that waits for apply', async () => {
        service.status.set('auth_required');
        pendingChanges = planOf(true, true);

        await service.applyAuthStatus({ ...READY_AUTH, oauth_sign_in: 'verified' });

        expect(service.status()).toBe('apply_required');
      });

      it('opens the chat when the running claude already has the provider', async () => {
        service.status.set('no_provider');
        pendingChanges = planOf(true, false);

        await service.applyAuthStatus(READY_AUTH);

        expect(service.status()).toBe('ready');
      });

      it('keeps the chat open for a git host change that touches claude and proxy', async () => {
        service.status.set('auth_required');
        pendingChanges = planOf(true, false);
        pendingChanges.plan.changes = [
          { service: 'claude', input: 'git hosts' },
          { service: 'proxy', input: 'git hosts' },
        ];

        await service.applyAuthStatus(READY_AUTH);

        expect(service.status()).toBe('ready');
      });

      it('gives no composer while the stack is stopped, though the provider is saved', async () => {
        service.status.set('no_provider');
        pendingChanges = planOf(false, true);
        const readyCb = vi.fn();
        const failedCb = vi.fn();
        service.onProjectReady(readyCb);
        service.onProjectFailed(failedCb);

        await service.applyAuthStatus(READY_AUTH);

        expect(service.status()).toBe('error');
        expect(service.error).toContain('Containers are not running');
        expect(readyCb).not.toHaveBeenCalled();
        expect(failedCb).toHaveBeenCalledTimes(1);
      });

      it('gives no composer at startup while the stack is stopped', async () => {
        service.status.set('loading');
        pendingChanges = planOf(false, false);

        await service.retryAuth();

        expect(service.status()).toBe('error');
        expect(service.error).toContain('Containers are not running');
      });

      it('turns a failed pending changes read into an error with its message', async () => {
        service.status.set('no_provider');
        const base = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args) => {
          if (cmd === 'get_pending_changes') throw new Error('settings unreadable');
          return base(cmd, args);
        };
        const failedCb = vi.fn();
        service.onProjectFailed(failedCb);

        await service.applyAuthStatus(READY_AUTH);

        expect(service.status()).toBe('error');
        expect(service.error).toBe('settings unreadable');
        expect(failedCb).toHaveBeenCalledWith('settings unreadable');
      });

      it('turns a failed pending changes read at startup into an error', async () => {
        const base = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args) => {
          if (cmd === 'get_pending_changes') throw new Error('settings unreadable');
          return base(cmd, args);
        };

        await service.retryAuth();

        expect(service.status()).toBe('error');
        expect(service.error).toBe('settings unreadable');
      });

      it('ignores a result that lands after a newer status write', async () => {
        service.status.set('no_provider');
        const gate = createDeferred<PendingChanges>();
        const base = mockTauri.invokeHandler;
        mockTauri.invokeHandler = async (cmd: string, args) =>
          cmd === 'get_pending_changes' ? gate.promise : base(cmd, args);
        const readyCb = vi.fn();
        service.onProjectReady(readyCb);

        const pending = service.applyAuthStatus(READY_AUTH);
        service.forceUnconfigured();
        gate.resolve(planOf(true, false));
        await pending;

        expect(service.status()).toBe('no_provider');
        expect(readyCb).not.toHaveBeenCalled();
      });

      describe('refreshReadiness after a provider save', () => {
        beforeEach(() => {
          service.status.set('no_provider');
        });

        it('moves no_provider to apply_required when the plan lists the provider', async () => {
          pendingChanges = planOf(true, true);
          const readyCb = vi.fn();
          service.onProjectReady(readyCb);

          await service.refreshReadiness('test');

          expect(service.status()).toBe('apply_required');
          expect(readyCb).not.toHaveBeenCalled();
        });

        it('moves no_provider to ready when the provider is already applied', async () => {
          await service.refreshReadiness('test');

          expect(service.status()).toBe('ready');
        });

        it('keeps the chat open for a pending git host change', async () => {
          service.status.set('ready');
          pendingChanges = planOf(true, false);
          pendingChanges.plan.changes = [{ service: 'claude', input: 'git hosts' }];

          await service.refreshReadiness('test');

          expect(service.status()).toBe('ready');
        });

        it('locks a ready chat when a saved provider change waits for Apply', async () => {
          service.status.set('ready');
          pendingChanges = planOf(true, true);

          await service.refreshReadiness('test');

          expect(service.status()).toBe('apply_required');
        });

        it('turns a stopped stack into an error', async () => {
          pendingChanges = planOf(false, true);

          await service.refreshReadiness('test');

          expect(service.status()).toBe('error');
        });

        it('turns a failed read into an error with its message', async () => {
          const base = mockTauri.invokeHandler;
          mockTauri.invokeHandler = async (cmd: string, args) => {
            if (cmd === 'get_pending_changes') throw new Error('settings unreadable');
            return base(cmd, args);
          };

          await service.refreshReadiness('test');

          expect(service.status()).toBe('error');
          expect(service.error).toBe('settings unreadable');
        });

        it('leaves a status alone while a switch or a start runs', async () => {
          service.status.set('starting');
          pendingChanges = planOf(true, true);

          await service.refreshReadiness('test');

          expect(service.status()).toBe('starting');
        });

        it('drops a result that lands after a newer status write', async () => {
          const gate = createDeferred<PendingChanges>();
          const base = mockTauri.invokeHandler;
          mockTauri.invokeHandler = async (cmd: string, args) =>
            cmd === 'get_pending_changes' ? gate.promise : base(cmd, args);

          const pending = service.refreshReadiness('test');
          service.forceUnconfigured();
          gate.resolve(planOf(true, true));
          await pending;

          expect(service.status()).toBe('no_provider');
        });

        it('does nothing for an applyAuthStatus without an active project', async () => {
          service.activeProject.set(null);

          await service.applyAuthStatus(READY_AUTH);

          expect(service.status()).toBe('no_provider');
        });
      });

      describe('Apply while the chat waits on no_provider or apply_required', () => {
        it('opens the chat once after Apply from no_provider', async () => {
          service.status.set('no_provider');
          const readyCb = vi.fn();
          service.onProjectReady(readyCb);

          await service.applyChanges('test', 'plan-1', true);

          expect(service.status()).toBe('ready');
          expect(readyCb).toHaveBeenCalledTimes(1);
        });

        it('opens the chat once and reads the plan once after Apply from apply_required', async () => {
          pendingChanges = planOf(true, true);
          service.status.set('no_provider');
          await service.refreshReadiness('test');
          expect(service.status()).toBe('apply_required');
          pendingChanges = planOf(true, false);
          const readyCb = vi.fn();
          const settledCb = vi.fn();
          service.onProjectReady(readyCb);
          service.onProjectSettled(settledCb);
          const reads = vi.spyOn(mockTauri, 'invoke');

          await service.applyChanges('test', 'plan-1', true);

          expect(readyCb).toHaveBeenCalledTimes(1);
          expect(settledCb).toHaveBeenCalledTimes(1);
          expect(reads.mock.calls.filter((c) => c[0] === 'get_pending_changes')).toHaveLength(1);
        });
      });

      describe('while waiting for Apply', () => {
        beforeEach(async () => {
          service.status.set('no_provider');
          pendingChanges = planOf(true, true);
          await service.applyAuthStatus(READY_AUTH);
          expect(service.status()).toBe('apply_required');
        });

        it('opens the chat when a plan read shows the provider applied elsewhere', () => {
          const readyCb = vi.fn();
          service.onProjectReady(readyCb);

          service.reconcileProviderApplied('test', planOf(true, false).plan, service.statusStamp());

          expect(service.status()).toBe('ready');
          expect(readyCb).toHaveBeenCalledTimes(1);
        });

        it('stays blocked when a plan read still lists the provider', () => {
          service.reconcileProviderApplied('test', planOf(true, true).plan, service.statusStamp());

          expect(service.status()).toBe('apply_required');
        });

        it('ignores a plan read that began before a status write', () => {
          const stamp = service.statusStamp();
          service.forceUnconfigured();
          service.status.set('apply_required');

          service.reconcileProviderApplied('test', planOf(true, false).plan, stamp);

          expect(service.status()).toBe('apply_required');
        });

        it('ignores a plan read of another project', () => {
          service.reconcileProviderApplied(
            'other',
            planOf(true, false).plan,
            service.statusStamp()
          );

          expect(service.status()).toBe('apply_required');
        });

        it('opens the chat when a finished bundle reconcile finds the provider applied', async () => {
          pendingChanges = planOf(true, false);

          mockTauri.dispatchEvent('bundle_reconcile_status', {
            ...MOCK_BUNDLE_RECONCILE_DONE,
            in_progress: false,
          });

          await vi.waitFor(() => expect(service.status()).toBe('ready'));
        });

        it('keeps the chat blocked while a bundle reconcile runs', async () => {
          pendingChanges = planOf(true, false);
          const reads = vi.spyOn(mockTauri, 'invoke');

          mockTauri.dispatchEvent('bundle_reconcile_status', {
            ...MOCK_BUNDLE_RECONCILE_DONE,
            in_progress: true,
          });

          expect(service.status()).toBe('apply_required');
          expect(reads).not.toHaveBeenCalledWith('get_pending_changes', expect.anything());
        });

        it('opens the chat when ensureContainersRunning finds the provider applied', async () => {
          pendingChanges = planOf(true, false);

          await service.ensureContainersRunning();

          expect(service.status()).toBe('ready');
        });
      });

      it('opens the chat after Apply once the backend shows the provider applied', async () => {
        service.status.set('no_provider');
        pendingChanges = planOf(true, true);
        await service.applyAuthStatus(READY_AUTH);
        expect(service.status()).toBe('apply_required');
        const readyCb = vi.fn();
        service.onProjectReady(readyCb);

        pendingChanges = planOf(true, false);
        await service.applyChanges('test', 'plan-1', true);

        expect(service.status()).toBe('ready');
        expect(readyCb).toHaveBeenCalled();
      });

      it('stays blocked after Apply while the backend still shows the provider waiting', async () => {
        service.status.set('no_provider');
        pendingChanges = planOf(true, true);
        await service.applyAuthStatus(READY_AUTH);

        await service.applyChanges('test', 'plan-1', true);

        expect(service.status()).toBe('apply_required');
      });

      it('drops the result when a project switch started meanwhile', async () => {
        service.status.set('no_provider');
        pendingChanges = planOf(true, true);
        const pending = service.applyAuthStatus(READY_AUTH);
        service.status.set('switching');
        mockTauri.dispatchEvent('project_switch_started', { project: 'other' });

        await pending;

        expect(service.status()).toBe('switching');
      });
    });
  });

  describe('isSettledOn', () => {
    beforeEach(async () => {
      await service.init();
    });

    it('is true for the active project while no switch runs', () => {
      expect(service.activeProject()).toBe('test');
      expect(service.isSettledOn('test')).toBe(true);
    });

    it('is false for any other project, and for none', () => {
      expect(service.isSettledOn('other')).toBe(false);
      expect(service.isSettledOn(null)).toBe(false);
    });

    it('is false for the active project from the moment a switch starts until it lands', () => {
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      expect(service.activeProject()).toBe('test');
      expect(service.isSettledOn('test')).toBe(false);
      expect(service.isSettledOn('other')).toBe(false);

      mockTauri.dispatchEvent('project_switch_failed', { project: 'test', error: 'failed' });
      expect(service.isSettledOn('test')).toBe(true);
    });

    it('is false after a switch lands until its status is resolved', async () => {
      const auth = createDeferred<unknown>();
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_auth_status' ? auth.promise : undefined;
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other' });

      expect(service.activeProject()).toBe('other');
      expect(service.isSettledOn('other')).toBe(false);

      auth.resolve({
        api_key_configured: false,
        oauth_authenticated: true,
        needs_anthropic_auth: true,
        provider_configured: true,
      });
      await new Promise((r) => setTimeout(r, 0));
      expect(service.isSettledOn('other')).toBe(true);
    });
  });

  describe('settledMark and isStillSettledOn', () => {
    beforeEach(async () => {
      await service.init();
    });

    it('a mark taken while settled holds until a switch starts', () => {
      const mark = service.settledMark('test');

      expect(mark).not.toBeNull();
      expect(service.isStillSettledOn('test', mark)).toBe(true);

      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      expect(service.isStillSettledOn('test', mark)).toBe(false);
    });

    it('a mark stays spent after a switch that failed back, while a new one holds', () => {
      const before = service.settledMark('test');
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_failed', { project: 'test', error: 'failed' });

      expect(service.isSettledOn('test')).toBe(true);
      expect(service.isStillSettledOn('test', before)).toBe(false);
      const after = service.settledMark('test');
      expect(service.isStillSettledOn('test', after)).toBe(true);
    });

    it('a mark taken during a switch or for another project never holds', () => {
      expect(service.settledMark('other')).toBeNull();
      expect(service.isStillSettledOn('other', service.settledMark('other'))).toBe(false);

      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      const during = service.settledMark('test');
      mockTauri.dispatchEvent('project_switch_failed', { project: 'test', error: 'failed' });

      expect(during).toBeNull();
      expect(service.isStillSettledOn('test', during)).toBe(false);
    });

    it('a mark holds only for the project it was taken for', () => {
      const mark = service.settledMark('test');

      expect(service.isStillSettledOn('other', mark)).toBe(false);
      expect(service.isStillSettledOn(null, mark)).toBe(false);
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

      const restart = service.applyChanges('test', null, true);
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

      await service.applyChanges('test', null, true);

      expect(order.indexOf('begin')).toBeLessThan(order.indexOf('invoke'));
      expect(order.indexOf('ready')).toBeLessThan(order.indexOf('complete'));
    });

    it('applyChanges runs the restart-failed listeners only when the restart fails', async () => {
      const failed = vi.fn();
      const complete = vi.fn();
      service.onRestartFailed(failed);
      service.onRestartComplete(complete);

      await expect(service.applyChanges('test', null, true)).resolves.toBe('applied');
      expect(failed).not.toHaveBeenCalled();

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose failed');
        return undefined;
      };
      await expect(service.applyChanges('test', null, true)).resolves.toBe('failed');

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

      await expect(service.applyChanges('test', null, true)).resolves.toBe('failed');

      expect(failed).not.toHaveBeenCalled();
    });

    it('applyChanges clears a stale auth_required after switching to a no-auth provider', async () => {
      service.status.set('auth_required');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        if (cmd === 'get_auth_status')
          return {
            api_key_configured: false,
            oauth_authenticated: false,
            needs_anthropic_auth: false,
            provider_configured: true,
          };
        return cmd === 'apply_pending_changes' ? APPLIED : undefined;
      };

      await service.applyChanges('test', null, true);

      expect(service.status()).toBe('ready');
    });

    it('applyChanges fires onProjectReady only when the status ends ready', async () => {
      service.status.set('auth_required');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_auth_status')
          return {
            api_key_configured: false,
            oauth_authenticated: false,
            needs_anthropic_auth: true,
            provider_configured: true,
          };
        return cmd === 'apply_pending_changes' ? APPLIED : undefined;
      };
      const readyCallback = vi.fn();
      service.onProjectReady(readyCallback);

      await service.applyChanges('test', null, true);

      expect(service.status()).toBe('auth_required');
      expect(readyCallback).not.toHaveBeenCalled();
    });

    it('applyChanges logs (not console) when invalidate_slash_cache fails but still succeeds', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'invalidate_slash_cache') throw new Error('cache gone');
        return cmd === 'apply_pending_changes' ? APPLIED : undefined;
      };

      await service.applyChanges('test', null, true);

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

      const promise = service.applyChanges('test', null, true);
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

      const outcome = await service.applyChanges('test', null, true);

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

      const promise = service.applyChanges('test', null, true);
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

      const promise = service.applyChanges('test', null, true);
      const inFlight = service.restartInFlight;

      await expect(promise).resolves.toBe('failed');
      await expect(inFlight).resolves.toBeUndefined();
      expect(service.restartInFlight).toBeNull();
    });

    it('an apply that outlasts a project switch blocks another apply until it ends', async () => {
      const first = createDeferred<ApplyOutcome>();
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'apply_pending_changes' ? first.promise : Promise.resolve(undefined);

      const older = service.applyChanges('test', null, true);
      const olderHandle = service.restartInFlight;
      await new Promise((r) => setTimeout(r, 0));
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_failed', { project: 'test', error: 'switch failed' });

      await expect(service.applyChanges('test', null, true)).resolves.toBe('skipped');
      expect(service.restarting).toBe(true);
      expect(service.restartInFlight).toBe(olderHandle);

      first.resolve(APPLIED);
      await older;

      expect(service.restarting).toBe(false);
      expect(service.restartInFlight).toBeNull();
    });

    it('an apply that ends on another project touches no shared state and runs no hook', async () => {
      const first = createDeferred<ApplyOutcome>();
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'apply_pending_changes' ? first.promise : Promise.resolve(undefined);
      const hooks = {
        ready: vi.fn(),
        settled: vi.fn(),
        complete: vi.fn(),
        failed: vi.fn(),
        abandoned: vi.fn(),
      };
      service.onProjectReady(hooks.ready);
      service.onProjectSettled(hooks.settled);
      service.onRestartComplete(hooks.complete);
      service.onRestartFailed(hooks.failed);
      service.onRestartAbandoned(hooks.abandoned);

      const older = service.applyChanges('test', null, true);
      await new Promise((r) => setTimeout(r, 0));
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other' });
      await new Promise((r) => setTimeout(r, 0));
      hooks.ready.mockClear();
      hooks.settled.mockClear();
      first.resolve(APPLIED);

      await expect(older).resolves.toBe('applied');

      expect(service.restarting).toBe(false);
      expect(service.restartError).toBe('');
      expect(hooks.ready).not.toHaveBeenCalled();
      expect(hooks.settled).not.toHaveBeenCalled();
      expect(hooks.complete).not.toHaveBeenCalled();
      expect(hooks.failed).not.toHaveBeenCalled();
      expect(hooks.abandoned).not.toHaveBeenCalled();
    });

    it('a failed apply of a project the app left does not set the error of the new one', async () => {
      const first = createDeferred<ApplyOutcome>();
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'apply_pending_changes' ? first.promise : Promise.resolve(undefined);

      const older = service.applyChanges('test', null, true);
      await new Promise((r) => setTimeout(r, 0));
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other' });
      first.reject(new Error('compose failed'));

      await expect(older).resolves.toBe('failed');

      expect(service.restartError).toBe('');
    });

    it('the restart-begin listeners run only for a plan that recreates claude', async () => {
      const begin = vi.fn().mockResolvedValue(undefined);
      service.onRestartBegin(begin);

      await service.applyChanges('test', null, false);
      expect(begin).not.toHaveBeenCalled();

      await service.applyChanges('test', null, true);
      expect(begin).toHaveBeenCalledTimes(1);
    });

    it('the restart-complete listeners run only when claude was recreated', async () => {
      const complete = vi.fn();
      service.onRestartComplete(complete);
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_pending_changes'
          ? { status: 'applied', applied: ['proxy'], note: null }
          : undefined;

      await service.applyChanges('test', null, false);
      expect(complete).not.toHaveBeenCalled();

      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'apply_pending_changes' ? APPLIED : undefined;
      await service.applyChanges('test', null, true);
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
      await service.applyChanges('test', null, true);
      expect(abandoned).toHaveBeenCalledTimes(2);

      await service.applyChanges('test', null, false);
      expect(abandoned).toHaveBeenCalledTimes(2);
    });

    it('a failed apply does not hand the turn back', async () => {
      const abandoned = vi.fn();
      service.onRestartAbandoned(abandoned);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose failed');
        return undefined;
      };

      await service.applyChanges('test', null, true);

      expect(abandoned).not.toHaveBeenCalled();
    });

    it('restartInFlight stays null for a restart that never started', async () => {
      service.restarting = true;

      await expect(service.applyChanges('test', null, true)).resolves.toBe('skipped');

      expect(service.restartInFlight).toBeNull();
    });

    it('applyChanges separates a restart it ran from one it never started', async () => {
      await expect(service.applyChanges('test', null, true)).resolves.toBe('applied');

      service.restarting = true;
      await expect(service.applyChanges('test', null, true)).resolves.toBe('skipped');

      service.restarting = false;
      service.activeProject.set(null);
      await expect(service.applyChanges(null, null, true)).resolves.toBe('skipped');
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

      await service.applyChanges('test', null, true);
      expect(service.restartError).toBe('first attempt failed');

      shouldFail = false;
      await service.applyChanges('test', null, true);
      expect(service.restartError).toBe('');
    });

    it('applyChanges is no-op when already restarting', async () => {
      service.restarting = true;
      const spy = vi.spyOn(mockTauri, 'invoke');
      const callsBefore = spy.mock.calls.length;

      await service.applyChanges('test', null, true);

      expect(spy.mock.calls.length).toBe(callsBefore);
    });

    it('applyChanges is no-op when no active project', async () => {
      service.activeProject.set(null);
      const spy = vi.spyOn(mockTauri, 'invoke');
      const callsBefore = spy.mock.calls.length;

      await service.applyChanges(null, null, true);

      expect(spy.mock.calls.length).toBe(callsBefore);
    });

    it('applyChanges invalidates the slash cache and fires onProjectReady + onProjectSettled on success', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      const readyCallback = vi.fn();
      const settledCallback = vi.fn();
      service.onProjectReady(readyCallback);
      service.onProjectSettled(settledCallback);

      await service.applyChanges('test', null, true);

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

      await service.applyChanges('test', null, true);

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

      await service.applyChanges('test', null, true);

      expect(service.restartError).toBe('');
      expect(readyCallback).toHaveBeenCalled();
      expect(settledCallback).toHaveBeenCalled();
    });

    it('applyChanges refuses a project the app is not settled on', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');

      await expect(service.applyChanges('other', null, true)).resolves.toBe('skipped');
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      await expect(service.applyChanges('test', null, true)).resolves.toBe('skipped');

      expect(spy).not.toHaveBeenCalledWith('apply_pending_changes', expect.anything());
      expect(service.restartInFlight).toBeNull();
    });

    function beginHeldOpen(): ReturnType<typeof createDeferred<void>> {
      const begin = createDeferred<void>();
      service.onRestartBegin(() => begin.promise);
      return begin;
    }

    it('a project switch that starts while the restart-begin listeners run restarts nothing', async () => {
      const begin = beginHeldOpen();
      const spy = vi.spyOn(mockTauri, 'invoke');
      const complete = vi.fn();
      service.onRestartComplete(complete);

      const restart = service.applyChanges('test', null, true);
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      begin.resolve();

      await expect(restart).resolves.toBe('skipped');
      expect(spy).not.toHaveBeenCalledWith('apply_pending_changes', expect.anything());
      expect(complete).not.toHaveBeenCalled();
      expect(service.restarting).toBe(false);
      expect(service.restartInFlight).toBeNull();
    });

    it('a project switch that fails back while the restart-begin listeners run restarts nothing', async () => {
      const begin = beginHeldOpen();
      const spy = vi.spyOn(mockTauri, 'invoke');

      const restart = service.applyChanges('test', null, true);
      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
      mockTauri.dispatchEvent('project_switch_failed', { project: 'test', error: 'switch failed' });
      expect(service.isSettledOn('test')).toBe(true);
      begin.resolve();

      await expect(restart).resolves.toBe('skipped');
      expect(spy).not.toHaveBeenCalledWith('apply_pending_changes', expect.anything());
    });

    it('a project switch clears the restart error and leaves the running apply alone', () => {
      service.restarting = true;
      service.restartError = 'error';

      mockTauri.dispatchEvent('project_switch_started', { project: 'other' });

      expect(service.restarting).toBe(true);
      expect(service.restartError).toBe('');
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
      service.activeProject.set('p');
      await service.applyChanges('p', null, true);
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
      service.activeProject.set('p');
      await service.applyChanges('p', null, true);
      expect(order).toEqual(['restart']);
    });
  });

  describe('health gate acceptance', () => {
    const gateWith = async (report: SystemHealthReport): Promise<void> => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_pending_changes') return pendingChanges;
        switch (cmd) {
          case 'list_projects':
            return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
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

  describe('authStatusToProjectStatus', () => {
    const auth = (o: Partial<AuthStatusResponse>): AuthStatusResponse => ({
      api_key_configured: false,
      oauth_authenticated: false,
      needs_anthropic_auth: true,
      provider_configured: true,
      ...o,
    });

    it('passes the backend discriminant through as the SSOT, overriding contradictory flags', () => {
      expect(
        authStatusToProjectStatus(
          auth({
            status: 'no_provider',
            provider_configured: true,
            api_key_configured: true,
            oauth_authenticated: true,
            needs_anthropic_auth: false,
          })
        )
      ).toBe('no_provider');
      expect(authStatusToProjectStatus(auth({ status: 'ready', provider_configured: false }))).toBe(
        'ready'
      );
      expect(
        authStatusToProjectStatus(
          auth({ status: 'auth_required', api_key_configured: true, oauth_authenticated: true })
        )
      ).toBe('auth_required');
    });

    it('no_provider wins first, regardless of credential flags', () => {
      expect(
        authStatusToProjectStatus(
          auth({ provider_configured: false, oauth_authenticated: true, api_key_configured: true })
        )
      ).toBe('no_provider');
    });

    it('ready when not needing anthropic auth', () => {
      expect(authStatusToProjectStatus(auth({ needs_anthropic_auth: false }))).toBe('ready');
    });

    it('ready when oauth or api key present', () => {
      expect(authStatusToProjectStatus(auth({ oauth_authenticated: true }))).toBe('ready');
      expect(authStatusToProjectStatus(auth({ api_key_configured: true }))).toBe('ready');
    });

    it('auth_required when anthropic auth needed and no credentials', () => {
      expect(authStatusToProjectStatus(auth({}))).toBe('auth_required');
    });
  });
});
