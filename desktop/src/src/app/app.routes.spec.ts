import { describe, it, expect, beforeEach, vi } from 'vitest';
import { Component, signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { Route, Router, provideRouter } from '@angular/router';
import { RouterTestingHarness } from '@angular/router/testing';

import { routes } from './app.routes';
import { settingsUnsavedChangesGuard } from './guards/settings-unsaved-changes.guard';
import { browserFlagGuard } from './guards/browser-flag.guard';
import { BrowserViewComponent } from './browser-view/browser-view.component';
import { ProjectsComponent } from './projects/projects.component';
import { ProjectStateService } from './services/project-state.service';
import { SettingsDirtyService } from './settings/settings-dirty.service';
import { TauriService } from './services/tauri.service';
import { MockTauriService } from './testing/mock-tauri.service';

describe('app routes', () => {
  function shellChild(path: string): Route | undefined {
    const shell = routes.find((r) => r.path === '');
    return shell?.children?.find((r) => r.path === path);
  }

  it('opens meeting transcription without a guard', () => {
    const route = shellChild('meeting-transcription');
    expect(route).toBeDefined();
    expect(route?.canActivate).toBeUndefined();
    expect(route?.canMatch).toBeUndefined();
  });

  it('the settings route carries the unsaved-changes deactivation guard', () => {
    expect(shellChild('settings')?.canDeactivate).toEqual([settingsUnsavedChangesGuard]);
  });

  it('the browser route is guarded by the browser flag and loads the browser view', async () => {
    const route = shellChild('browser');
    expect(route?.canActivate).toEqual([browserFlagGuard]);
    expect(await route?.loadComponent?.()).toBe(BrowserViewComponent);
  });

  it('the projects routes carry the unsaved-changes deactivation guard', () => {
    for (const path of [
      'projects',
      'projects/:project/:section',
      'projects/:project/plugins/:slug',
    ]) {
      expect(shellChild(path)?.canDeactivate).toEqual([settingsUnsavedChangesGuard]);
    }
  });

  it('the projects routes load the Projects view', async () => {
    for (const path of [
      'projects',
      'projects/:project/:section',
      'projects/:project/plugins/:slug',
    ]) {
      expect(await shellChild(path)?.loadComponent?.()).toBe(ProjectsComponent);
    }
  });
});

@Component({ template: '' })
class StubViewComponent {}

describe('project route redirects', () => {
  let harness: RouterTestingHarness;
  let router: Router;

  beforeEach(async () => {
    const shell = routes.find((r) => r.path === '');
    const children = (shell?.children ?? []).map((route) =>
      route.loadComponent ? { ...route, loadComponent: () => StubViewComponent } : route
    );
    TestBed.configureTestingModule({ providers: [provideRouter([{ path: '', children }])] });
    const projectState = TestBed.inject(ProjectStateService);
    projectState.projects.set([
      { name: 'speedwave', dir: '/Users/m/code/speedwave' },
      { name: 'resql', dir: '/Users/m/code/resql' },
    ]);
    projectState.defaultProject.set('speedwave');
    router = TestBed.inject(Router);
    harness = await RouterTestingHarness.create();
  });

  async function open(url: string): Promise<string> {
    await harness.navigateByUrl(url);
    return router.url;
  }

  it('sends /integrations to the integrations of the default project', async () => {
    expect(await open('/integrations')).toBe('/projects/speedwave/integrations');
  });

  it('sends /plugins to the plugins of the default project', async () => {
    expect(await open('/plugins')).toBe('/projects/speedwave/plugins');
  });

  it('sends /plugins/figma to the plugin of the default project', async () => {
    expect(await open('/plugins/figma')).toBe('/projects/speedwave/plugins/figma');
  });

  it('follows another default project', async () => {
    TestBed.inject(ProjectStateService).defaultProject.set('resql');

    expect(await open('/integrations')).toBe('/projects/resql/integrations');
  });

  it('sends the old routes to the Projects view while no default project is known', async () => {
    TestBed.inject(ProjectStateService).defaultProject.set(null);

    expect(await open('/plugins/figma')).toBe('/projects');
  });

  it('opens /projects as it is', async () => {
    expect(await open('/projects')).toBe('/projects');
  });

  it('opens a subsection of a registered project as it is', async () => {
    expect(await open('/projects/resql/security')).toBe('/projects/resql/security');
  });

  it('sends an unknown subsection to General', async () => {
    expect(await open('/projects/resql/billing')).toBe('/projects/resql/general');
  });

  it('sends an unknown project to /projects', async () => {
    expect(await open('/projects/nope/llm')).toBe('/projects');
  });

  it('opens the plugin of a registered project as it is', async () => {
    expect(await open('/projects/resql/plugins/figma')).toBe('/projects/resql/plugins/figma');
  });

  it('sends the plugin of an unknown project to /projects', async () => {
    expect(await open('/projects/nope/plugins/figma')).toBe('/projects');
  });
});

function stubbedShellChildren() {
  const shell = routes.find((r) => r.path === '');
  return (shell?.children ?? []).map((route) =>
    route.loadComponent ? { ...route, loadComponent: () => StubViewComponent } : route
  );
}

describe('project routes before the project list is loaded', () => {
  let harness: RouterTestingHarness;

  beforeEach(async () => {
    const mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects') {
        await new Promise((resolve) => setTimeout(resolve, 30));
        return {
          projects: [
            { name: 'speedwave', dir: '/Users/m/code/speedwave' },
            { name: 'resql', dir: '/Users/m/code/resql' },
          ],
          default_project: 'speedwave',
        };
      }
      if (cmd === 'get_bundle_reconcile_state') return { in_progress: true, last_error: null };
      return undefined;
    };
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriService, useValue: mockTauri },
        provideRouter([{ path: '', children: stubbedShellChildren() }]),
      ],
    });
    harness = await RouterTestingHarness.create();
  });

  it('keeps a deep link to a subsection of a project that loads later', async () => {
    await harness.navigateByUrl('/projects/resql/llm');

    expect(TestBed.inject(Router).url).toBe('/projects/resql/llm');
  });

  it('sends /integrations to the default project that loads later', async () => {
    await harness.navigateByUrl('/integrations');

    expect(TestBed.inject(Router).url).toBe('/projects/speedwave/integrations');
  });

  it('still sends an unknown project to /projects once the list is loaded', async () => {
    await harness.navigateByUrl('/projects/nope/llm');

    expect(TestBed.inject(Router).url).toBe('/projects');
  });
});

describe('leaving the Projects view with unsaved changes', () => {
  let harness: RouterTestingHarness;
  let router: Router;
  let dirty: SettingsDirtyService;

  beforeEach(async () => {
    TestBed.configureTestingModule({
      providers: [provideRouter([{ path: '', children: stubbedShellChildren() }])],
    });
    const projectState = TestBed.inject(ProjectStateService);
    projectState.projects.set([
      { name: 'speedwave', dir: '/Users/m/code/speedwave' },
      { name: 'resql', dir: '/Users/m/code/resql' },
    ]);
    projectState.defaultProject.set('speedwave');
    dirty = TestBed.inject(SettingsDirtyService);
    dirty.register({ name: 'LLM provider', isDirty: signal(true), save: vi.fn() });
    router = TestBed.inject(Router);
    harness = await RouterTestingHarness.create('/projects/speedwave/llm');
  });

  async function leaveAnswering(url: string, choice: 'stay' | 'discard'): Promise<void> {
    const navigation = harness.navigateByUrl(url);
    await vi.waitFor(() => expect(dirty.promptOpen()).toBe(true));
    dirty.resolvePrompt(choice);
    await navigation;
  }

  it('asks before another project opens and stays when told to', async () => {
    await leaveAnswering('/projects/resql/llm', 'stay');

    expect(router.url).toBe('/projects/speedwave/llm');
  });

  it('asks before another subsection opens and leaves when the edits are discarded', async () => {
    await leaveAnswering('/projects/speedwave/security', 'discard');

    expect(router.url).toBe('/projects/speedwave/security');
  });

  it('asks before the view is left for another screen', async () => {
    await leaveAnswering('/usage', 'stay');

    expect(router.url).toBe('/projects/speedwave/llm');
  });
});
