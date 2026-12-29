import { describe, it, expect, vi, beforeEach } from 'vitest';

import { ComponentFixture, TestBed } from '@angular/core/testing';
import { ProjectSwitcherComponent } from './project-switcher.component';
import { LoggerService } from '../services/logger.service';
import { TauriService } from '../services/tauri.service';
import { ProjectStateService } from '../services/project-state.service';
import { ChatStateService } from '../services/chat-state.service';
import { UiStateService } from '../services/ui-state.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { createDeferred } from '../testing/deferred';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));

describe('ProjectSwitcherComponent', () => {
  let component: ProjectSwitcherComponent;
  let fixture: ComponentFixture<ProjectSwitcherComponent>;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;
  let ui: UiStateService;
  let mockLogError: ReturnType<typeof vi.fn>;

  beforeEach(async () => {
    vi.clearAllMocks();
    mockLogError = vi.fn();
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'list_projects':
          return { projects: [], default_project: null };
        default:
          return undefined;
      }
    };

    await TestBed.configureTestingModule({
      imports: [ProjectSwitcherComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        {
          provide: LoggerService,
          useValue: { error: mockLogError, debug: vi.fn(), info: vi.fn(), warn: vi.fn() },
        },
      ],
    }).compileComponents();

    fixture = TestBed.createComponent(ProjectSwitcherComponent);
    component = fixture.componentInstance;
    projectState = TestBed.inject(ProjectStateService);
    ui = TestBed.inject(UiStateService);
    ui.closeProjectSwitcher();
  });

  it('has correct initial state', () => {
    expect(projectState.projects()).toEqual([]);
    expect(projectState.viewProject()).toBeNull();
    expect(component.showAddForm()).toBe(false);
    expect(component.pendingDeleteName()).toBeNull();
  });

  describe('visibility binding (UiStateService.projectSwitcherOpen)', () => {
    it('does not render the dropdown when projectSwitcherOpen() is false', () => {
      fixture.detectChanges();
      const dropdown = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-dropdown"]'
      );
      expect(dropdown).toBeNull();
    });

    it('renders the dropdown when projectSwitcherOpen() is true', () => {
      ui.toggleProjectSwitcher();
      fixture.detectChanges();
      const dropdown = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-dropdown"]'
      );
      expect(dropdown).not.toBeNull();
    });

    it('opens the dropdown directly under the anchor it was opened from', () => {
      ui.toggleProjectSwitcher(96);
      fixture.detectChanges();
      const dropdown: HTMLElement = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-dropdown"]'
      );
      expect(dropdown.style.top).toBe('100px');
    });

    it('hides the dropdown again when closed via UiStateService', () => {
      ui.toggleProjectSwitcher();
      fixture.detectChanges();
      ui.closeProjectSwitcher();
      fixture.detectChanges();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-dropdown"]')
      ).toBeNull();
    });
  });

  describe('choosing a project', () => {
    beforeEach(async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_projects')
          return {
            projects: [
              { name: 'alpha', dir: '/tmp/alpha' },
              { name: 'beta', dir: '/tmp/beta' },
            ],
            default_project: 'alpha',
          };
        return undefined;
      };
      await projectState.init();
    });

    it('viewProject() shows the project in the views and closes the dropdown without touching the backend', () => {
      ui.toggleProjectSwitcher();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      component.viewProject('beta');

      expect(projectState.viewProject()).toBe('beta');
      expect(projectState.defaultProject()).toBe('alpha');
      expect(invokeSpy).not.toHaveBeenCalled();
      expect(ui.projectSwitcherOpen()).toBe(false);
    });

    it('marks the default project and offers "make default" on the others only', () => {
      ui.toggleProjectSwitcher();
      fixture.detectChanges();

      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-default-alpha"]')
      ).not.toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-default-beta"]')
      ).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-make-default-alpha"]')
      ).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-make-default-beta"]')
      ).not.toBeNull();
    });

    it('makeDefault() calls set_default_project and moves the default marker', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.makeDefault('beta');

      expect(invokeSpy).toHaveBeenCalledWith('set_default_project', { name: 'beta' });
      expect(projectState.defaultProject()).toBe('beta');
    });

    it('makeDefault() logs the backend error and keeps the default', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_default_project') throw new Error("Project 'nope' not found");
        return undefined;
      };

      await component.makeDefault('nope');

      expect(mockLogError).toHaveBeenCalledWith(
        "Failed to set the default project: Error: Project 'nope' not found"
      );
      expect(projectState.defaultProject()).toBe('alpha');
    });
  });

  describe('add-project modal lifecycle', () => {
    it('openAddForm() makes the modal visible and closes the dropdown', () => {
      ui.toggleProjectSwitcher();
      expect(ui.projectSwitcherOpen()).toBe(true);
      component.openAddForm();
      expect(component.showAddForm()).toBe(true);
      expect(ui.projectSwitcherOpen()).toBe(false);
    });

    it('closeAddForm() hides the modal and leaves the dropdown closed', () => {
      ui.toggleProjectSwitcher();
      component.openAddForm();
      component.closeAddForm();
      expect(component.showAddForm()).toBe(false);
      expect(ui.projectSwitcherOpen()).toBe(false);
    });

    it('onProjectAdded() closes the modal and the dropdown and opens a tab in the new project', async () => {
      ui.toggleProjectSwitcher();
      component.openAddForm();
      const chat = TestBed.inject(ChatStateService);
      const openTab = vi.spyOn(chat, 'openTab').mockResolvedValue('t1');

      await component.onProjectAdded({ name: 'gamma', dir: '/tmp/gamma' });

      expect(component.showAddForm()).toBe(false);
      expect(ui.projectSwitcherOpen()).toBe(false);
      expect(openTab).toHaveBeenCalledWith('gamma');
    });

    it('onProjectAdded() at the tab limit opens no tab and says so in the dropdown', async () => {
      const chat = TestBed.inject(ChatStateService);
      vi.spyOn(chat, 'canOpenTab').mockReturnValue(false);
      const openTab = vi.spyOn(chat, 'openTab');

      await component.onProjectAdded({ name: 'gamma', dir: '/tmp/gamma' });
      fixture.detectChanges();

      expect(openTab).not.toHaveBeenCalled();
      expect(component.addNotice()).toBe('Maximum 10 tabs. Close a tab to open another.');
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-add-notice"]')
          ?.textContent
      ).toContain('Maximum 10 tabs. Close a tab to open another.');
    });
  });

  describe('project list rendering', () => {
    beforeEach(async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_projects')
          return {
            projects: [
              { name: 'speedwave', dir: '/tmp/sw' },
              { name: 'speedwave-plugins', dir: '/tmp/sw-plugins' },
              { name: 'experiments', dir: '/tmp/exp' },
            ],
            default_project: 'speedwave',
          };
        return undefined;
      };
      await projectState.init();
    });

    it('returns every project unfiltered', () => {
      expect(component.visibleProjects().length).toBe(3);
    });

    it('marks the active project with isActive=true and disables its row', () => {
      ui.toggleProjectSwitcher();
      fixture.detectChanges();
      const active = component.visibleProjects().find((v) => v.isActive);
      expect(active?.project.name).toBe('speedwave');
      const row = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-item-speedwave"]'
      ) as HTMLButtonElement;
      expect(row).not.toBeNull();
      expect(row.disabled).toBe(true);
    });

    it('marks the active row with aria-current="true" on the focusable button and an sr-only label', () => {
      ui.toggleProjectSwitcher();
      fixture.detectChanges();
      const row = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-item-speedwave"]'
      ) as HTMLButtonElement;
      expect(row.getAttribute('aria-current')).toBe('true');
      const srOnly = row.querySelector('.sr-only');
      expect(srOnly?.textContent).toContain('current project');
      const inactive = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-item-speedwave-plugins"]'
      ) as HTMLButtonElement;
      expect(inactive.getAttribute('aria-current')).toBeNull();
    });

    it('renders the info glyph for every project row', () => {
      ui.toggleProjectSwitcher();
      fixture.detectChanges();
      const activeInfo = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-item-info-speedwave"]'
      );
      expect(activeInfo).not.toBeNull();
      const inactiveInfo = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-item-info-speedwave-plugins"]'
      );
      expect(inactiveInfo).not.toBeNull();
    });
  });

  describe('remove project', () => {
    beforeEach(async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_projects')
          return {
            projects: [
              { name: 'alpha', dir: '/tmp/alpha' },
              { name: 'beta', dir: '/tmp/beta' },
            ],
            default_project: 'alpha',
          };
        return undefined;
      };
      await projectState.init();
      ui.toggleProjectSwitcher();
      fixture.detectChanges();
    });

    it('requestRemove() swaps the row into the confirm prompt', () => {
      component.requestRemove('beta');
      fixture.detectChanges();
      expect(component.pendingDeleteName()).toBe('beta');
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-confirm-beta"]')
      ).not.toBeNull();
    });

    it('the confirm prompt counts the open tabs of the project that goes', async () => {
      const chat = TestBed.inject(ChatStateService);
      await chat.openTab('beta');
      await chat.openTab('beta');
      await chat.openTab('alpha');
      component.requestRemove('beta');
      fixture.detectChanges();
      const count = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-confirm-tabs-beta"]'
      );
      expect(count.textContent.trim()).toBe('2 open tabs will close.');
    });

    it('the confirm prompt says "tab" for a single open tab', async () => {
      const chat = TestBed.inject(ChatStateService);
      await chat.openTab('beta');
      component.requestRemove('beta');
      fixture.detectChanges();
      const count = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-confirm-tabs-beta"]'
      );
      expect(count.textContent.trim()).toBe('1 open tab will close.');
    });

    it('the confirm prompt names no tabs when the project has none open', async () => {
      const chat = TestBed.inject(ChatStateService);
      await chat.openTab('alpha');
      component.requestRemove('beta');
      fixture.detectChanges();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-confirm-beta"]')
      ).not.toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-confirm-tabs-beta"]')
      ).toBeNull();
    });

    it('cancelRemove() restores the row without invoking the backend', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      component.requestRemove('beta');
      component.cancelRemove();
      fixture.detectChanges();
      expect(component.pendingDeleteName()).toBeNull();
      expect(invokeSpy).not.toHaveBeenCalledWith('remove_project', expect.anything());
    });

    it('confirmRemove() invokes remove_project and clears the pending state', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      component.requestRemove('beta');
      await component.confirmRemove('beta');
      expect(invokeSpy).toHaveBeenCalledWith('remove_project', { name: 'beta' });
      expect(component.pendingDeleteName()).toBeNull();
    });

    it('confirmRemove() marks the row as removing and blocks a second removal until it settles', async () => {
      const pendingRemove = createDeferred();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'remove_project') return pendingRemove.promise;
        if (cmd === 'list_projects')
          return {
            projects: [
              { name: 'alpha', dir: '/tmp/alpha' },
              { name: 'beta', dir: '/tmp/beta' },
              { name: 'gamma', dir: '/tmp/gamma' },
            ],
            default_project: 'alpha',
          };
        return undefined;
      };
      await projectState.reloadProjects();
      component.requestRemove('beta');
      const inFlight = component.confirmRemove('beta');
      fixture.detectChanges();
      expect(component.removingName()).toBe('beta');
      expect(component.pendingDeleteName()).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-removing-beta"]')
      ).not.toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-remove-beta"]')
      ).toBeNull();
      const itemButton = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-item-beta"]'
      ) as HTMLButtonElement | null;
      expect(itemButton?.disabled).toBe(true);

      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-remove-gamma"]')
      ).toBeNull();
      const gammaButton = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-item-gamma"]'
      ) as HTMLButtonElement | null;
      expect(gammaButton?.disabled).toBe(true);
      component.requestRemove('gamma');
      expect(component.pendingDeleteName()).toBeNull();
      await component.confirmRemove('gamma');
      expect(invokeSpy).not.toHaveBeenCalledWith('remove_project', { name: 'gamma' });
      expect(component.removingName()).toBe('beta');

      pendingRemove.resolve();
      await inFlight;
      fixture.detectChanges();
      expect(component.removingName()).toBeNull();
      expect(gammaButton?.disabled).toBe(false);
    });

    it('confirmRemove() restores the row and surfaces the error when the backend fails', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'remove_project')
          throw new Error("Failed to start the container engine to clean up 'beta': boot failed");
        return undefined;
      };
      await component.confirmRemove('beta');
      fixture.detectChanges();
      expect(component.removingName()).toBeNull();
      expect(component.removeError()).toEqual({
        msg: "Failed to start the container engine to clean up 'beta': boot failed",
        project: 'beta',
      });
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-removing-beta"]')
      ).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-switcher-remove-beta"]')
      ).not.toBeNull();
    });

    it('confirmRemove() shows the backend error under the row and logs it', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'remove_project') throw new Error("Project 'beta' not found");
        return undefined;
      };

      await component.confirmRemove('beta');
      fixture.detectChanges();

      const inline = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-remove-error-beta"]'
      );
      expect(inline?.textContent).toContain("Project 'beta' not found");
      expect(mockLogError).toHaveBeenCalledWith(
        "Failed to remove project: Project 'beta' not found"
      );
    });

    it('clears pendingDeleteName and removeError when the dropdown closes', () => {
      component.requestRemove('beta');
      component.removeError.set({ msg: 'boom', project: 'beta' });
      ui.closeProjectSwitcher();
      fixture.detectChanges();
      expect(component.pendingDeleteName()).toBeNull();
      expect(component.removeError()).toBeNull();
    });

    it('clears pendingDeleteName when the pending project disappears from the list', async () => {
      component.requestRemove('beta');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_projects')
          return {
            projects: [{ name: 'alpha', dir: '/tmp/alpha' }],
            default_project: 'alpha',
          };
        return undefined;
      };
      await projectState.reloadProjects();
      fixture.detectChanges();
      expect(component.pendingDeleteName()).toBeNull();
    });

    it('does not render trash button or confirm UI on the active row', () => {
      const activeTrash = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-remove-alpha"]'
      );
      expect(activeTrash).toBeNull();
      const inactiveTrash = fixture.nativeElement.querySelector(
        '[data-testid="project-switcher-remove-beta"]'
      );
      expect(inactiveTrash).not.toBeNull();
    });
  });
});
