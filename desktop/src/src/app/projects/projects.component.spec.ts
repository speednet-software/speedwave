import { describe, it, expect, beforeEach, vi } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { Router, provideRouter } from '@angular/router';
import { RouterTestingHarness } from '@angular/router/testing';
import { ProjectsComponent } from './projects.component';
import { ProjectListComponent } from './project-list/project-list.component';
import { ProjectSettingsComponent } from './project-settings/project-settings.component';
import { projectSectionGuard, projectPluginGuard } from '../guards/projects-route.guard';
import { CreateProjectModalComponent } from '../shared/create-project-modal/create-project-modal.component';
import { ChatStateService } from '../services/chat-state.service';
import { ProjectStateService } from '../services/project-state.service';
import { TauriService } from '../services/tauri.service';
import { MockTauriService } from '../testing/mock-tauri.service';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));

describe('ProjectsComponent', () => {
  let harness: RouterTestingHarness;
  let router: Router;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;

  beforeEach(async () => {
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string) =>
      cmd === 'list_available_ides' ? [] : undefined;
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriService, useValue: mockTauri },
        provideRouter([
          { path: 'projects', component: ProjectsComponent },
          {
            path: 'projects/:project/plugins/:slug',
            canActivate: [projectPluginGuard],
            component: ProjectsComponent,
          },
          {
            path: 'projects/:project/:section',
            canActivate: [projectSectionGuard],
            component: ProjectsComponent,
          },
        ]),
      ],
    });
    projectState = TestBed.inject(ProjectStateService);
    projectState.projects.set([
      { name: 'speedwave', dir: '/Users/m/code/speedwave' },
      { name: 'resql', dir: '/Users/m/code/resql' },
    ]);
    projectState.defaultProject.set('speedwave');
    router = TestBed.inject(Router);
    harness = await RouterTestingHarness.create();
  });

  async function open(url: string): Promise<ProjectsComponent> {
    return harness.navigateByUrl(url, ProjectsComponent);
  }

  function settings(): ProjectSettingsComponent {
    return harness.fixture.debugElement.query(By.directive(ProjectSettingsComponent))
      .componentInstance as ProjectSettingsComponent;
  }

  function list(): ProjectListComponent {
    return harness.fixture.debugElement.query(By.directive(ProjectListComponent))
      .componentInstance as ProjectListComponent;
  }

  it('opens on the default project, General', async () => {
    await open('/projects');
    harness.detectChanges();

    expect(settings().project()).toBe('speedwave');
    expect(settings().section()).toBe('general');
    expect(list().selected()).toBe('speedwave');
  });

  it('shows the project and subsection of the route', async () => {
    await open('/projects/resql/ide');
    harness.detectChanges();

    expect(settings().project()).toBe('resql');
    expect(settings().section()).toBe('ide');
    expect(list().selected()).toBe('resql');
  });

  it('shows the plugin of the route in the Plugins subsection', async () => {
    await open('/projects/resql/plugins/figma');
    harness.detectChanges();

    expect(settings().project()).toBe('resql');
    expect(settings().section()).toBe('plugins');
    expect(settings().slug()).toBe('figma');
  });

  it('hands the sign-in a chat asked for to the settings of its project only', async () => {
    await open('/projects/speedwave/llm?signIn=anthropic');
    harness.detectChanges();
    expect(settings().signInTo()).toBe('anthropic');

    list().selectedChange.emit('resql');
    await harness.fixture.whenStable();
    harness.detectChanges();

    expect(settings().signInTo()).toBeNull();
  });

  it('selecting a project in the list changes the route and keeps the subsection', async () => {
    await open('/projects/speedwave/ide');
    harness.detectChanges();

    list().selectedChange.emit('resql');
    await harness.fixture.whenStable();
    harness.detectChanges();

    expect(router.url).toBe('/projects/resql/ide');
    expect(settings().project()).toBe('resql');
  });

  it('selecting a project leaves the chat tabs and the default project as they are', async () => {
    const chat = TestBed.inject(ChatStateService);
    await chat.openTab('speedwave');
    await chat.openTab('speedwave');
    await open('/projects');
    harness.detectChanges();
    const invokeSpy = vi.spyOn(mockTauri, 'invoke');
    const tabsBefore = Array.from(chat.tabs().values()).map((store) => store.project);

    list().selectedChange.emit('resql');
    await harness.fixture.whenStable();
    harness.detectChanges();

    expect(settings().project()).toBe('resql');
    expect(Array.from(chat.tabs().values()).map((store) => store.project)).toEqual(tabsBefore);
    expect(projectState.defaultProject()).toBe('speedwave');
    expect(invokeSpy).not.toHaveBeenCalledWith('set_default_project', expect.anything());
  });

  it('follows the default project while the route names none', async () => {
    await open('/projects');
    projectState.defaultProject.set('resql');
    harness.detectChanges();

    expect(settings().project()).toBe('resql');
  });

  it('leaves for /projects when the project of the route is removed', async () => {
    await open('/projects/resql/general');
    harness.detectChanges();

    projectState.projects.set([{ name: 'speedwave', dir: '/Users/m/code/speedwave' }]);
    harness.detectChanges();
    await harness.fixture.whenStable();

    expect(router.url).toBe('/projects');
    harness.detectChanges();
    expect(settings().project()).toBe('speedwave');
  });

  it('shows an empty state without projects', async () => {
    projectState.projects.set([]);
    projectState.defaultProject.set(null);

    await open('/projects');
    harness.detectChanges();

    expect(
      harness.routeNativeElement?.querySelector('[data-testid="projects-empty"]')
    ).not.toBeNull();
    expect(harness.fixture.debugElement.query(By.directive(ProjectSettingsComponent))).toBeNull();
  });

  describe('add project', () => {
    function modal(): CreateProjectModalComponent {
      return harness.fixture.debugElement.query(By.directive(CreateProjectModalComponent))
        .componentInstance as CreateProjectModalComponent;
    }

    function addButton(): HTMLElement | null {
      return harness.routeNativeElement?.querySelector('[data-testid="project-list-add"]') ?? null;
    }

    it('opens the add-project dialog with the add_project command from the top bar', async () => {
      await open('/projects');
      harness.detectChanges();
      expect(modal().open()).toBe(false);

      const button = addButton();
      expect(button).not.toBeNull();
      button?.click();
      harness.detectChanges();

      expect(modal().open()).toBe(true);
      expect(modal().command()).toBe('add_project');
    });

    it('offers Add project while no project is registered', async () => {
      projectState.projects.set([]);
      projectState.defaultProject.set(null);

      await open('/projects');
      harness.detectChanges();

      expect(addButton()).not.toBeNull();
    });

    it('reloads the projects and opens the added project', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_available_ides') {
          return [];
        }
        return cmd === 'list_projects'
          ? {
              projects: [
                { name: 'speedwave', dir: '/Users/m/code/speedwave' },
                { name: 'resql', dir: '/Users/m/code/resql' },
                { name: 'acme', dir: '/Users/m/code/acme' },
              ],
              default_project: 'speedwave',
            }
          : undefined;
      };
      await open('/projects/speedwave/ide');
      harness.detectChanges();

      modal().created.emit({ name: 'acme', dir: '/Users/m/code/acme' });
      await harness.fixture.whenStable();
      harness.detectChanges();

      expect(router.url).toBe('/projects/acme/ide');
      expect(settings().project()).toBe('acme');
      expect(modal().open()).toBe(false);
    });

    it('opens a chat tab in the added project', async () => {
      const chat = TestBed.inject(ChatStateService);
      await open('/projects');
      harness.detectChanges();

      modal().created.emit({ name: 'acme', dir: '/Users/m/code/acme' });
      await harness.fixture.whenStable();
      harness.detectChanges();

      expect(chat.activeStore().project).toBe('acme');
      expect(
        Array.from(chat.tabs().values()).filter((store) => store.project === 'acme')
      ).toHaveLength(1);
      expect(
        harness.routeNativeElement?.querySelector('[data-testid="projects-add-notice"]')
      ).toBeNull();
    });

    it('opens no tab at the tab limit and says so', async () => {
      const chat = TestBed.inject(ChatStateService);
      for (let i = 0; i < 10; i++) await chat.openTab('speedwave');
      await open('/projects');
      harness.detectChanges();

      modal().created.emit({ name: 'acme', dir: '/Users/m/code/acme' });
      await harness.fixture.whenStable();
      harness.detectChanges();

      expect(Array.from(chat.tabs().values()).map((store) => store.project)).not.toContain('acme');
      expect(
        harness.routeNativeElement
          ?.querySelector('[data-testid="projects-add-notice"]')
          ?.textContent?.trim()
      ).toBe('Maximum 10 tabs. Close a tab to open another.');
    });

    it('shows why the chat tab of the added project did not open', async () => {
      const chat = TestBed.inject(ChatStateService);
      vi.spyOn(chat, 'openTab').mockRejectedValue(new Error('The chat session did not start.'));
      await open('/projects');
      harness.detectChanges();

      modal().created.emit({ name: 'acme', dir: '/Users/m/code/acme' });
      await harness.fixture.whenStable();
      harness.detectChanges();

      expect(
        harness.routeNativeElement
          ?.querySelector('[data-testid="projects-add-notice"]')
          ?.textContent?.trim()
      ).toBe('The chat session did not start.');
    });

    it('says so when the last free tab is taken while the projects reload', async () => {
      const chat = TestBed.inject(ChatStateService);
      for (let i = 0; i < 9; i++) await chat.openTab('speedwave');
      await open('/projects');
      harness.detectChanges();
      vi.spyOn(projectState, 'reloadProjects').mockImplementation(async () => {
        await chat.openTab('speedwave');
      });

      modal().created.emit({ name: 'acme', dir: '/Users/m/code/acme' });
      await harness.fixture.whenStable();
      harness.detectChanges();

      expect(Array.from(chat.tabs().values()).map((store) => store.project)).not.toContain('acme');
      expect(
        harness.routeNativeElement
          ?.querySelector('[data-testid="projects-add-notice"]')
          ?.textContent?.trim()
      ).toBe('Maximum 10 tabs. Close a tab to open another.');
    });

    it('drops the tab limit message after a project is added with a free tab', async () => {
      const chat = TestBed.inject(ChatStateService);
      for (let i = 0; i < 10; i++) await chat.openTab('speedwave');
      await open('/projects');
      harness.detectChanges();
      modal().created.emit({ name: 'acme', dir: '/Users/m/code/acme' });
      await harness.fixture.whenStable();
      await chat.requestCloseTab(chat.activeTabId());

      modal().created.emit({ name: 'resql2', dir: '/Users/m/code/resql2' });
      await harness.fixture.whenStable();
      harness.detectChanges();

      expect(chat.activeStore().project).toBe('resql2');
      expect(
        harness.routeNativeElement?.querySelector('[data-testid="projects-add-notice"]')
      ).toBeNull();
    });
  });
});
