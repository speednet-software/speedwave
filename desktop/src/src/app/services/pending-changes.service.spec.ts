import { describe, it, expect, vi, beforeEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { PendingChangesService } from './pending-changes.service';
import { ProjectStateService } from './project-state.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { createDeferred } from '../testing/deferred';
import { makeMockLogger } from '../testing/mock-logger';
import type { ApplyOutcome, PendingChanges } from '../models/pending-changes';

function pendingWith(id: string, lastError: string | null = null): PendingChanges {
  return {
    plan: {
      id,
      stack_running: true,
      provider_pending: false,
      note: null,
      services: [{ service: 'proxy', restart_needed: { reason: 'changed: model' } }],
      changes: [{ service: 'proxy', input: 'model' }],
    },
    last_apply_error: lastError,
  };
}

const APPLIED: ApplyOutcome = { status: 'applied', applied: ['proxy'], note: null };
const STALE: ApplyOutcome = { status: 'stale', applied: [], note: null };

describe('PendingChangesService', () => {
  let service: PendingChangesService;
  let projectState: ProjectStateService;
  let mockTauri: MockTauriService;
  let mockLogger: ReturnType<typeof makeMockLogger>;
  let plan: PendingChanges;
  let applyOutcome: ApplyOutcome;

  beforeEach(() => {
    plan = pendingWith('plan-1');
    applyOutcome = APPLIED;
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_pending_changes') return plan;
      if (cmd === 'apply_pending_changes') return applyOutcome;
      return undefined;
    };
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
      ],
    });
    projectState = TestBed.inject(ProjectStateService);
    projectState.defaultProject.set('test');
    projectState.setStatus(projectState.defaultProject() ?? '', 'ready');
    service = TestBed.inject(PendingChangesService);
  });

  describe('following a project', () => {
    it('reads and applies the plan of the followed project instead of the default one', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      projectState.projects.set([
        { name: 'test', dir: '/tmp/test' },
        { name: 'other', dir: '/tmp/other' },
      ]);
      projectState.setStatus('other', 'ready');

      service.follow('other');
      await service.refresh();

      expect(service.shown()).toBe('other');
      expect(spy).toHaveBeenCalledWith('get_pending_changes', { project: 'other' });
      expect(service.pending()).toEqual(plan);
      expect(service.canApply()).toBe(true);
    });

    it('goes back to the default project when the followed project is released', () => {
      service.follow('other');
      service.unfollow('other');

      expect(service.shown()).toBe('test');
    });

    it('ignores the release of a project that is not followed', () => {
      service.follow('other');
      service.unfollow('third');

      expect(service.shown()).toBe('other');
    });
  });

  describe('refresh', () => {
    it('reads the plan of the active project', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.refresh();

      expect(spy).toHaveBeenCalledWith('get_pending_changes', { project: 'test' });
      expect(service.pending()).toEqual(plan);
    });

    it('reads the plan of the project it is given', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');
      projectState.defaultProject.set('other');

      await service.refresh('other');

      expect(spy).toHaveBeenCalledWith('get_pending_changes', { project: 'other' });
    });

    it('clears the plan when there is no active project', async () => {
      await service.refresh();
      projectState.defaultProject.set(null);

      await service.refresh();

      expect(service.pending()).toBeNull();
    });

    it('drops a plan that arrives after the app moved to another project', async () => {
      const late = createDeferred<PendingChanges>();
      mockTauri.invokeHandler = async () => late.promise;

      const refreshing = service.refresh('test');
      projectState.defaultProject.set('other');
      late.resolve(plan);
      await refreshing;

      expect(service.pending()).toBeNull();
    });

    it('keeps the read of the active project when a refresh for another project comes late', async () => {
      const slow = createDeferred<PendingChanges>();
      mockTauri.invokeHandler = async () => slow.promise;
      const reading = service.refresh('test');

      await service.refresh('other');
      slow.resolve(plan);
      await reading;

      expect(service.pending()?.plan.id).toBe('plan-1');
    });

    it('keeps the stale notice when a refresh for another project comes late', async () => {
      await service.refresh();
      applyOutcome = STALE;
      await service.apply();
      await vi.waitFor(() => expect(service.staleNotice()).not.toBeNull());

      await service.refresh('other');

      expect(service.staleNotice()).not.toBeNull();
    });

    it('shows no plan of the old project when the read of the new one fails', async () => {
      await service.refresh();
      mockTauri.invokeHandler = async () => {
        throw new Error('backend gone');
      };
      projectState.defaultProject.set('other');

      await service.refresh('other');

      expect(service.pending()).toBeNull();
    });

    it('opens the chat that waits for Apply when a read shows the provider applied elsewhere', async () => {
      projectState.setStatus(projectState.defaultProject() ?? '', 'apply_required');
      plan = { ...pendingWith('plan-2'), plan: { ...pendingWith('plan-2').plan, changes: [] } };

      await service.refresh();

      expect(projectState.statusOf('test')).toBe('ready');
    });

    it('keeps the chat locked while a read still lists the provider change', async () => {
      projectState.setStatus(projectState.defaultProject() ?? '', 'apply_required');
      plan = {
        ...pendingWith('plan-2'),
        plan: {
          ...pendingWith('plan-2').plan,
          changes: [{ service: 'claude', input: 'LLM provider' }],
          provider_pending: true,
        },
      };

      await service.refresh();

      expect(projectState.statusOf('test')).toBe('apply_required');
    });

    it('ignores a read that finishes after a newer one for the same project', async () => {
      const slow = createDeferred<PendingChanges>();
      mockTauri.invokeHandler = async () => slow.promise;
      const older = service.refresh('test');
      mockTauri.invokeHandler = async () => pendingWith('plan-newer');
      await service.refresh('test');

      slow.resolve(pendingWith('plan-older'));
      await older;

      expect(service.pending()?.plan.id).toBe('plan-newer');
    });

    it('clears the stale notice on every refresh', async () => {
      await service.refresh();
      applyOutcome = STALE;
      await service.apply();
      await vi.waitFor(() => expect(service.staleNotice()).not.toBeNull());

      await service.refresh();

      expect(service.staleNotice()).toBeNull();
    });

    it('shows the stale notice only on the project it belongs to', async () => {
      await service.refresh();
      applyOutcome = STALE;
      await service.apply();
      await vi.waitFor(() => expect(service.staleNotice()).not.toBeNull());

      projectState.defaultProject.set('other');

      expect(service.staleNotice()).toBeNull();
    });

    it('keeps the plan on screen and logs when the read fails', async () => {
      await service.refresh();
      mockTauri.invokeHandler = async () => {
        throw new Error('backend gone');
      };

      await service.refresh();

      expect(service.pending()).toEqual(plan);
      expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('backend gone'));
    });
  });

  describe('apply', () => {
    it('sends the id of the plan on screen', async () => {
      await service.refresh();
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.apply();

      expect(spy).toHaveBeenCalledWith('apply_pending_changes', {
        project: 'test',
        expected: 'plan-1',
      });
    });

    it('does nothing without a plan on screen', async () => {
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.apply();

      expect(spy).not.toHaveBeenCalledWith('apply_pending_changes', expect.anything());
    });

    it('reads the plan again after an apply that went through', async () => {
      await service.refresh();
      plan = { ...pendingWith('plan-2'), plan: { ...plan.plan, id: 'plan-2', services: [] } };

      await service.apply();

      await vi.waitFor(() => expect(service.pending()?.plan.id).toBe('plan-2'));
      expect(service.staleNotice()).toBeNull();
    });

    it('shows the last apply error that the plan read brings after a failed apply', async () => {
      await service.refresh();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'apply_pending_changes') throw new Error('compose up failed');
        return cmd === 'get_pending_changes'
          ? pendingWith('plan-1', 'compose up failed')
          : undefined;
      };

      await service.apply();

      await vi.waitFor(() => expect(service.pending()?.last_apply_error).toBe('compose up failed'));
      expect(service.staleNotice()).toBeNull();
    });

    it('raises the stale notice and reads the plan again when the plan changed meanwhile', async () => {
      await service.refresh();
      applyOutcome = STALE;
      plan = pendingWith('plan-2');

      await service.apply();

      expect(service.staleNotice()).toContain('settings changed');
      await vi.waitFor(() => expect(service.pending()?.plan.id).toBe('plan-2'));
    });

    it('clears the stale notice when the next apply starts', async () => {
      await service.refresh();
      applyOutcome = STALE;
      await service.apply();
      await vi.waitFor(() => expect(service.staleNotice()).not.toBeNull());

      applyOutcome = APPLIED;
      await service.apply();

      expect(service.staleNotice()).toBeNull();
    });

    it('tells the project state whether the plan recreates claude', async () => {
      const spy = vi.spyOn(projectState, 'applyChanges');
      await service.refresh();
      await service.apply();
      expect(spy).toHaveBeenLastCalledWith('test', 'plan-1', false);

      plan = {
        ...plan,
        plan: {
          ...plan.plan,
          id: 'plan-2',
          services: [{ service: 'claude', restart_needed: { reason: 'changed: model' } }],
        },
      };
      await service.refresh();
      await service.apply();

      expect(spy).toHaveBeenLastCalledWith('test', 'plan-2', true);
    });

    it('reports applying while the project state restarts containers', () => {
      expect(service.applying()).toBe(false);

      projectState.restarting = true;

      expect(service.applying()).toBe(true);
    });
  });

  describe('canApply', () => {
    it('is true for a plan on a running stack of a ready project', async () => {
      await service.refresh();

      expect(service.canApply()).toBe(true);
    });

    it('is false without a plan', () => {
      expect(service.canApply()).toBe(false);
    });

    it('is false when the stack is not running', async () => {
      plan = { ...plan, plan: { ...plan.plan, stack_running: false } };
      await service.refresh();

      expect(service.canApply()).toBe(false);
    });

    it('is true for a running stack with no provider or a provider not applied yet', async () => {
      await service.refresh();

      projectState.setStatus(projectState.defaultProject() ?? '', 'no_provider');
      expect(service.canApply()).toBe(true);
      projectState.setStatus(projectState.defaultProject() ?? '', 'apply_required');
      expect(service.canApply()).toBe(true);
    });

    it('is false while the project loads or an apply runs', async () => {
      await service.refresh();

      projectState.setStatus(projectState.defaultProject() ?? '', 'loading');
      expect(service.canApply()).toBe(false);
      projectState.setStatus(projectState.defaultProject() ?? '', 'auth_required');
      expect(service.canApply()).toBe(true);
      projectState.restarting = true;
      expect(service.canApply()).toBe(false);
    });

    it('does not apply when it is false', async () => {
      await service.refresh();
      projectState.setStatus(projectState.defaultProject() ?? '', 'loading');
      const spy = vi.spyOn(mockTauri, 'invoke');

      await service.apply();

      expect(spy).not.toHaveBeenCalledWith('apply_pending_changes', expect.anything());
    });
  });

  it('reads the plan again after a model pick re-rendered the containers', async () => {
    plan = pendingWith('plan-9');

    await projectState.applyChanges('test', 'plan-1', true);

    await vi.waitFor(() => expect(service.pending()?.plan.id).toBe('plan-9'));
  });
});
