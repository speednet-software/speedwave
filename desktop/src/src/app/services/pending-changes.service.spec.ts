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
      note: null,
      services: [{ service: 'proxy', restart_needed: { reason: 'zmieniono: model' } }],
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
    projectState.activeProject.set('test');
    projectState.status.set('ready');
    service = TestBed.inject(PendingChangesService);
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
      projectState.activeProject.set('other');

      await service.refresh('other');

      expect(spy).toHaveBeenCalledWith('get_pending_changes', { project: 'other' });
    });

    it('clears the plan when there is no active project', async () => {
      await service.refresh();
      projectState.activeProject.set(null);

      await service.refresh();

      expect(service.pending()).toBeNull();
    });

    it('drops a plan that arrives after the app moved to another project', async () => {
      const late = createDeferred<PendingChanges>();
      mockTauri.invokeHandler = async () => late.promise;

      const refreshing = service.refresh('test');
      projectState.activeProject.set('other');
      late.resolve(plan);
      await refreshing;

      expect(service.pending()).toBeNull();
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

    it('reports applying while the project state restarts containers', () => {
      expect(service.applying()).toBe(false);

      projectState.restarting = true;

      expect(service.applying()).toBe(true);
    });
  });

  it('reads the plan again after a model pick re-rendered the containers', async () => {
    plan = pendingWith('plan-9');

    projectState.notifyRestartComplete();

    await vi.waitFor(() => expect(service.pending()?.plan.id).toBe('plan-9'));
  });
});
