import { describe, it, expect, vi, beforeEach } from 'vitest';
import { signal, type WritableSignal } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { PendingChangesBarComponent } from './pending-changes-bar.component';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ProjectStateService } from '../../services/project-state.service';
import type { PendingChanges } from '../../models/pending-changes';

function pending(overrides: Partial<PendingChanges['plan']> = {}, lastError: string | null = null) {
  const value: PendingChanges = {
    plan: {
      id: 'plan-1',
      stack_running: true,
      provider_pending: false,
      note: null,
      services: [
        { service: 'proxy', restart_needed: { reason: 'changed: model' } },
        { service: 'hub', restart_needed: null },
      ],
      changes: [
        { service: 'proxy', input: 'model' },
        { service: 'proxy', input: 'server address' },
      ],
      ...overrides,
    },
    last_apply_error: lastError,
  };
  return value;
}

describe('PendingChangesBarComponent', () => {
  let fixture: ComponentFixture<PendingChangesBarComponent>;
  let state: WritableSignal<PendingChanges | null>;
  let applying: WritableSignal<boolean>;
  let canApply: WritableSignal<boolean>;
  let staleNotice: WritableSignal<string | null>;
  let service: { refresh: ReturnType<typeof vi.fn>; apply: ReturnType<typeof vi.fn> };
  let projectState: ProjectStateService;

  const el = (id: string): HTMLElement | null =>
    fixture.nativeElement.querySelector(`[data-testid="${id}"]`);
  const show = async (value: PendingChanges | null): Promise<void> => {
    state.set(value);
    await fixture.whenStable();
    fixture.detectChanges();
  };

  beforeEach(() => {
    state = signal(null);
    applying = signal(false);
    canApply = signal(true);
    staleNotice = signal(null);
    service = { refresh: vi.fn().mockResolvedValue(undefined), apply: vi.fn() };
    TestBed.configureTestingModule({
      imports: [PendingChangesBarComponent],
      providers: [
        {
          provide: PendingChangesService,
          useValue: {
            pending: state.asReadonly(),
            applying,
            canApply,
            staleNotice,
            refresh: service.refresh,
            apply: service.apply,
          },
        },
      ],
    });
    projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set('test');
    fixture = TestBed.createComponent(PendingChangesBarComponent);
    fixture.detectChanges();
  });

  it('is not rendered while nothing is pending', async () => {
    await show(pending({ services: [{ service: 'proxy', restart_needed: null }], changes: [] }));

    expect(el('pending-changes-bar')).toBeNull();
  });

  it('lists each service to recreate with its reason and changed inputs', async () => {
    await show(pending());

    const rows = fixture.nativeElement.querySelectorAll('[data-testid="pending-changes-list"] li');
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toContain('proxy');
    expect(rows[0].textContent).toContain('changed: model');
    expect(rows[0].textContent).toContain('model, server address');
  });

  it('keeps the heading, the hint and Apply outside the list of changes', async () => {
    await show(pending());

    const list = el('pending-changes-list') as HTMLElement;
    for (const id of ['pending-changes-heading', 'pending-changes-hint', 'pending-changes-apply']) {
      expect(el(id)).not.toBeNull();
      expect(list.contains(el(id))).toBe(false);
    }
    expect([...list.children].every((child) => child.tagName === 'LI')).toBe(true);
  });

  it('lists a changed input of a service without a recorded reason', async () => {
    await show(
      pending({
        services: [{ service: 'hub', restart_needed: null }],
        changes: [{ service: 'hub', input: 'read-only mode' }],
      })
    );

    expect(el('pending-changes-list')?.textContent).toContain('hub');
    expect(el('pending-changes-list')?.textContent).toContain('read-only mode');
  });

  it('says that a restart is needed for all settings to take effect', async () => {
    await show(pending());

    expect(el('pending-changes-hint')?.textContent).toContain(
      'A restart (Apply) is needed for all settings to take effect.'
    );
  });

  it('shows the plan note when there is one', async () => {
    await show(pending({ note: 'applies at the next start' }));

    expect(el('pending-changes-note')?.textContent).toContain('applies at the next start');
  });

  it('shows no note element without a note', async () => {
    await show(pending());

    expect(el('pending-changes-note')).toBeNull();
  });

  it('shows the last apply error as a status', async () => {
    await show(pending({}, 'compose up failed'));

    const error = el('pending-changes-error');
    expect(error?.textContent).toContain('compose up failed');
    expect(error?.getAttribute('role')).toBe('status');
  });

  it('shows the bar for a last apply error even when the plan lists nothing', async () => {
    await show(pending({ services: [], changes: [] }, 'the last start failed'));

    expect(el('pending-changes-bar')).not.toBeNull();
    expect(el('pending-changes-list')).toBeNull();
  });

  it('shows the stale-plan message', async () => {
    staleNotice.set('Plan changed.');
    await show(pending());

    expect(el('pending-changes-stale')?.textContent).toContain('Plan changed.');
  });

  it('applies when Apply is clicked', async () => {
    await show(pending());

    (el('pending-changes-apply') as HTMLButtonElement).click();

    expect(service.apply).toHaveBeenCalledTimes(1);
  });

  it('disables Apply and says so while applying', async () => {
    await show(pending());
    applying.set(true);
    canApply.set(false);
    await fixture.whenStable();
    fixture.detectChanges();

    const button = el('pending-changes-apply') as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(button.textContent).toContain('Applying');
  });

  it('disables Apply and keeps the plan note when the plan cannot be applied now', async () => {
    canApply.set(false);
    await show(pending({ stack_running: false, note: 'applies at the next start' }));

    const button = el('pending-changes-apply') as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(button.textContent).toContain('Apply');
    expect(el('pending-changes-note')?.textContent).toContain('applies at the next start');
  });

  it('keeps the bar on screen while an apply runs against an empty plan', async () => {
    await show(pending({ services: [], changes: [] }));
    applying.set(true);
    await fixture.whenStable();
    fixture.detectChanges();

    expect(el('pending-changes-bar')).not.toBeNull();
  });

  it('reads the plan when mounted and again when the active project changes', async () => {
    await fixture.whenStable();
    expect(service.refresh).toHaveBeenCalledWith('test');

    projectState.activeProject.set('other');
    await fixture.whenStable();
    fixture.detectChanges();

    expect(service.refresh).toHaveBeenLastCalledWith('other');
  });
});
