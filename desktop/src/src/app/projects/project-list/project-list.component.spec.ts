import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { CdkDrag, CdkDropList, type CdkDragDrop } from '@angular/cdk/drag-drop';
import { ProjectListComponent } from './project-list.component';
import { CreateProjectModalComponent } from '../../shared/create-project-modal/create-project-modal.component';
import { ChatStateService } from '../../services/chat-state.service';
import { ProjectStateService } from '../../services/project-state.service';
import { TauriService } from '../../services/tauri.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import type { ProjectEntry } from '../../models/update';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));

const THREE: ProjectEntry[] = [
  { name: 'speedwave', dir: '/Users/m/code/speedwave' },
  { name: 'resql', dir: '/Users/m/code/resql' },
  { name: 'presale', dir: '/Users/m/Documents/presale' },
];

describe('ProjectListComponent', () => {
  let fixture: ComponentFixture<ProjectListComponent>;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;
  let chat: ChatStateService;
  let registered: ProjectEntry[];
  let defaultProject: string;

  beforeEach(async () => {
    registered = [...THREE];
    defaultProject = 'speedwave';
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'list_projects':
          return { projects: registered, default_project: defaultProject };
        case 'remove_project':
          registered = registered.filter((p) => p.name !== args?.['name']);
          defaultProject = defaultProject === args?.['name'] ? registered[0].name : defaultProject;
          return null;
        default:
          return undefined;
      }
    };

    await TestBed.configureTestingModule({
      imports: [ProjectListComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }],
    }).compileComponents();

    projectState = TestBed.inject(ProjectStateService);
    chat = TestBed.inject(ChatStateService);
    projectState.projects.set(THREE);
    projectState.defaultProject.set('speedwave');

    fixture = TestBed.createComponent(ProjectListComponent);
    fixture.componentRef.setInput('selected', 'speedwave');
    fixture.detectChanges();
  });

  function el<T extends HTMLElement = HTMLElement>(testId: string): T | null {
    return fixture.nativeElement.querySelector(`[data-testid="${testId}"]`);
  }

  function names(): string[] {
    return Array.from(
      (fixture.nativeElement as HTMLElement).querySelectorAll('[data-testid^="project-list-item-"]')
    ).map((row) => row.getAttribute('data-testid')!.replace('project-list-item-', ''));
  }

  function drop(previousIndex: number, currentIndex: number): void {
    const list = fixture.debugElement.query(By.directive(CdkDropList)).injector.get(CdkDropList);
    list.dropped.emit({ previousIndex, currentIndex } as CdkDragDrop<unknown, unknown, string>);
  }

  async function settle(): Promise<void> {
    await fixture.whenStable();
    fixture.detectChanges();
  }

  it('lists the projects in the order of the settings', () => {
    expect(names()).toEqual(['speedwave', 'resql', 'presale']);
    expect(el('project-list-count')?.textContent?.trim()).toBe('3');
  });

  it('shows the tab count of each project', async () => {
    await chat.openTab('resql');
    await chat.openTab('resql');
    await vi.waitFor(() => expect(chat.tabCounts().get('speedwave')).toBe(1));
    fixture.detectChanges();

    expect(el('project-list-tabs-resql')?.textContent?.trim()).toBe('2 tabs');
    expect(el('project-list-tabs-speedwave')?.textContent?.trim()).toBe('1 tab');
    expect(el('project-list-tabs-presale')?.textContent?.trim()).toBe('no tabs');
  });

  it('gives every project a drag handle', () => {
    const drags = fixture.debugElement
      .queryAll(By.directive(CdkDrag))
      .map((d) => d.injector.get(CdkDrag<string>));

    expect(drags.map((d) => d.data)).toEqual(['speedwave', 'resql', 'presale']);
    expect(el('project-list-grip-presale')).not.toBeNull();
  });

  describe('reorder', () => {
    it('stores the dragged project at the slot it was dropped on', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      drop(2, 0);
      await settle();

      expect(invokeSpy).toHaveBeenCalledWith('reorder_projects', {
        names: ['presale', 'speedwave', 'resql'],
      });
      expect(names()).toEqual(['presale', 'speedwave', 'resql']);
    });

    it('stores nothing when a project is dropped where it was', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      drop(1, 1);
      await settle();

      expect(invokeSpy).not.toHaveBeenCalledWith('reorder_projects', expect.anything());
      expect(names()).toEqual(['speedwave', 'resql', 'presale']);
    });

    it('keeps the order shown when the store refuses it', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'reorder_projects') throw new Error('project order must list every project');
        return undefined;
      };

      drop(2, 0);
      await settle();

      expect(names()).toEqual(['speedwave', 'resql', 'presale']);
      expect(el('project-list-error')?.textContent?.trim()).toBe(
        'Could not reorder the projects: project order must list every project'
      );
    });

    it('clears the message once a later reorder succeeds', async () => {
      let refuse = true;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'reorder_projects' && refuse) throw new Error('refused');
        return undefined;
      };
      drop(2, 0);
      await settle();
      refuse = false;

      drop(2, 0);
      await settle();

      expect(el('project-list-error')).toBeNull();
    });
  });

  describe('default project', () => {
    it('marks the default project with a star that is not a button', () => {
      expect(el('project-list-default-speedwave')).not.toBeNull();
      expect(el('project-list-make-default-speedwave')).toBeNull();
      expect(el('project-list-make-default-resql')).not.toBeNull();
    });

    it('stores the project of the clicked star as the default project', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      el('project-list-make-default-resql')?.click();
      await settle();

      expect(invokeSpy).toHaveBeenCalledWith('set_default_project', { name: 'resql' });
      expect(projectState.defaultProject()).toBe('resql');
      expect(el('project-list-default-resql')).not.toBeNull();
      expect(el('project-list-make-default-speedwave')).not.toBeNull();
    });

    it('says so when the store refuses the new default project', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_default_project') throw new Error('project is not registered');
        return undefined;
      };

      el('project-list-make-default-resql')?.click();
      await settle();

      expect(el('project-list-error')?.textContent?.trim()).toBe(
        'Could not set the default project: project is not registered'
      );
      expect(projectState.defaultProject()).toBe('speedwave');
    });
  });

  describe('selection', () => {
    it('reports the clicked project and touches neither the chat tabs nor the default project', async () => {
      await chat.openTab('speedwave');
      await chat.openTab('speedwave');
      const selected: string[] = [];
      fixture.componentInstance.selectedChange.subscribe((name) => selected.push(name));
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const tabsBefore = Array.from(chat.tabs().values()).map((store) => store.project);

      el('project-list-select-resql')?.click();
      await settle();

      expect(selected).toEqual(['resql']);
      expect(Array.from(chat.tabs().values()).map((store) => store.project)).toEqual(tabsBefore);
      expect(projectState.defaultProject()).toBe('speedwave');
      expect(invokeSpy).not.toHaveBeenCalledWith('set_default_project', expect.anything());
    });

    it('marks the selected project as current', () => {
      expect(el('project-list-select-speedwave')?.getAttribute('aria-current')).toBe('true');
      expect(el('project-list-select-resql')?.getAttribute('aria-current')).toBeNull();
    });
  });

  describe('removal', () => {
    function confirmText(project: string): string {
      return (el(`project-list-confirm-text-${project}`)?.textContent ?? '')
        .replace(/\s+/g, ' ')
        .trim();
    }

    it('asks first, naming the tabs, the directory and the next default project', async () => {
      await chat.openTab('speedwave');
      await vi.waitFor(() => expect(chat.tabCounts().get('speedwave')).toBe(2));

      el('project-list-remove-speedwave')?.click();
      fixture.detectChanges();

      expect(confirmText('speedwave')).toBe(
        'Remove speedwave from Speedwave? Its 2 chat tabs close and its containers stop. Files in /Users/m/code/speedwave stay on disk. resql becomes the default project.'
      );
      expect(el('project-list-confirm-yes-speedwave')?.textContent?.trim()).toBe('Remove');
      expect(el('project-list-confirm-no-speedwave')?.textContent?.trim()).toBe('Cancel');
    });

    it('uses the singular for one chat tab', async () => {
      await chat.openTab('resql');

      el('project-list-remove-resql')?.click();
      fixture.detectChanges();

      expect(confirmText('resql')).toBe(
        'Remove resql from Speedwave? Its 1 chat tab closes and its containers stop. Files in /Users/m/code/resql stay on disk.'
      );
    });

    it('names no tabs when the project has none, and no next default for another project', () => {
      el('project-list-remove-presale')?.click();
      fixture.detectChanges();

      expect(confirmText('presale')).toBe(
        'Remove presale from Speedwave? Its containers stop. Files in /Users/m/Documents/presale stay on disk.'
      );
    });

    it('removes nothing before the confirmation', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      el('project-list-remove-resql')?.click();
      fixture.detectChanges();

      expect(invokeSpy).not.toHaveBeenCalledWith('remove_project', expect.anything());
    });

    it('keeps the project when the confirmation is cancelled', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      el('project-list-remove-resql')?.click();
      fixture.detectChanges();
      el('project-list-confirm-no-resql')?.click();
      fixture.detectChanges();

      expect(el('project-list-confirm-resql')).toBeNull();
      expect(names()).toEqual(['speedwave', 'resql', 'presale']);
      expect(invokeSpy).not.toHaveBeenCalledWith('remove_project', expect.anything());
    });

    it('removes the default project with its tabs and hands the default to the next project', async () => {
      await chat.openTab('speedwave');
      await chat.openTab('resql');
      await vi.waitFor(() => expect(chat.tabCounts().get('speedwave')).toBe(2));
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      el('project-list-remove-speedwave')?.click();
      fixture.detectChanges();
      el('project-list-confirm-yes-speedwave')?.click();
      await settle();
      await vi.waitFor(() => expect(chat.tabs().size).toBe(1));

      expect(invokeSpy).toHaveBeenCalledWith('remove_project', { name: 'speedwave' });
      expect(names()).toEqual(['resql', 'presale']);
      expect(projectState.defaultProject()).toBe('resql');
      expect(Array.from(chat.tabs().values()).map((store) => store.project)).toEqual(['resql']);
    });

    it('shows the error under the project when the removal fails', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'remove_project') throw new Error('containers did not stop');
        return undefined;
      };

      el('project-list-remove-resql')?.click();
      fixture.detectChanges();
      el('project-list-confirm-yes-resql')?.click();
      await settle();

      expect(el('project-list-error-resql')?.textContent?.trim()).toBe('containers did not stop');
      expect(names()).toEqual(['speedwave', 'resql', 'presale']);
    });
  });

  describe('add project', () => {
    function modal(): CreateProjectModalComponent {
      return fixture.debugElement.query(By.directive(CreateProjectModalComponent))
        .componentInstance as CreateProjectModalComponent;
    }

    it('opens the add-project dialog with the add_project command', () => {
      expect(modal().open()).toBe(false);

      el('project-list-add')?.click();
      fixture.detectChanges();

      expect(modal().open()).toBe(true);
      expect(modal().command()).toBe('add_project');
    });

    it('reloads the list and reports the added project as selected', async () => {
      const selected: string[] = [];
      fixture.componentInstance.selectedChange.subscribe((name) => selected.push(name));
      registered = [...THREE, { name: 'acme', dir: '/Users/m/code/acme' }];

      modal().created.emit({ name: 'acme', dir: '/Users/m/code/acme' });
      await settle();

      expect(names()).toEqual(['speedwave', 'resql', 'presale', 'acme']);
      expect(selected).toEqual(['acme']);
      expect(modal().open()).toBe(false);
    });
  });
});
