import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { signal } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { UnsavedChangesModalComponent } from './unsaved-changes-modal.component';
import { SettingsDirtyService } from './settings-dirty.service';

describe('UnsavedChangesModalComponent', () => {
  let fixture: ComponentFixture<UnsavedChangesModalComponent>;
  let registry: SettingsDirtyService;

  const click = (testId: string): void =>
    (document.querySelector(`[data-testid="${testId}"]`) as HTMLElement).click();

  const openPrompt = (): Promise<string> => {
    const pending = registry.confirmLeave();
    fixture.detectChanges();
    return pending;
  };

  beforeEach(async () => {
    await TestBed.configureTestingModule({
      imports: [UnsavedChangesModalComponent],
    }).compileComponents();
    registry = TestBed.inject(SettingsDirtyService);
    fixture = TestBed.createComponent(UnsavedChangesModalComponent);
    fixture.detectChanges();
  });

  afterEach(() => {
    registry.resolvePrompt('stay');
  });

  it('renders nothing while no prompt is open', () => {
    expect(document.querySelector('[data-testid="settings-unsaved-modal"]')).toBeNull();
  });

  it('names the dirty sections while a prompt is open', async () => {
    registry.register({ name: 'Telemetry', isDirty: signal(true), save: async () => {} });

    const pending = openPrompt();

    expect(document.querySelector('[data-testid="settings-unsaved-modal"]')).not.toBeNull();
    expect(document.querySelector('[data-testid="modal-body"]')?.textContent).toContain(
      'Telemetry'
    );
    expect(document.querySelector('[data-testid="unsaved-stay-btn"]')).toBeNull();
    click('unsaved-close-btn');
    await expect(pending).resolves.toBe('stay');
  });

  it('save and discard resolve their choices and the close button resolves stay', async () => {
    registry.register({ name: 'Security', isDirty: signal(true), save: async () => {} });

    const save = openPrompt();
    click('unsaved-save-btn');
    await expect(save).resolves.toBe('save');

    const discard = openPrompt();
    click('unsaved-discard-btn');
    await expect(discard).resolves.toBe('discard');

    const stay = openPrompt();
    click('unsaved-close-btn');
    await expect(stay).resolves.toBe('stay');
  });
});
