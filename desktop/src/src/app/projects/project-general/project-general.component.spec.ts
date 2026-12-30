import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { ProjectGeneralComponent } from './project-general.component';
import { ProjectStateService } from '../../services/project-state.service';
import { TauriService } from '../../services/tauri.service';
import { MockTauriService } from '../../testing/mock-tauri.service';

describe('ProjectGeneralComponent', () => {
  let fixture: ComponentFixture<ProjectGeneralComponent>;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;

  beforeEach(async () => {
    mockTauri = new MockTauriService();
    await TestBed.configureTestingModule({
      imports: [ProjectGeneralComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }],
    }).compileComponents();

    projectState = TestBed.inject(ProjectStateService);
    projectState.projects.set([
      { name: 'speedwave', dir: '/Users/m/code/speedwave' },
      { name: 'resql', dir: '/Users/m/code/resql' },
    ]);
    projectState.defaultProject.set('speedwave');
    fixture = TestBed.createComponent(ProjectGeneralComponent);
  });

  function show(project: string): void {
    fixture.componentRef.setInput('project', project);
    fixture.detectChanges();
  }

  function el(testId: string): HTMLElement | null {
    return fixture.nativeElement.querySelector(`[data-testid="${testId}"]`);
  }

  it('shows the directory of the project read-only', () => {
    show('resql');

    expect(el('project-dir')?.textContent?.trim()).toBe('/Users/m/code/resql');
    expect(fixture.nativeElement.querySelector('input')).toBeNull();
  });

  it('shows the default badge and no button for the default project', () => {
    show('speedwave');

    expect(el('project-default-badge')?.textContent?.trim()).toBe('default');
    expect(el('project-make-default')).toBeNull();
  });

  it('offers Make default for another project and stores it', async () => {
    const invokeSpy = vi.spyOn(mockTauri, 'invoke');
    show('resql');

    expect(el('project-make-default')?.textContent?.trim()).toBe('Make default');
    el('project-make-default')?.click();
    await fixture.whenStable();
    fixture.detectChanges();

    expect(invokeSpy).toHaveBeenCalledWith('set_default_project', { name: 'resql' });
    expect(el('project-default-badge')).not.toBeNull();
    expect(el('project-make-default')).toBeNull();
  });
});
