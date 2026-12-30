import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { PluginCatalogComponent } from './plugin-catalog.component';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ProjectStateService } from '../../services/project-state.service';
import { TauriService } from '../../services/tauri.service';
import { MockTauriService } from '../../testing/mock-tauri.service';

interface Installed {
  slug: string;
  name: string;
  version: string;
}

const PLUGINS: Installed[] = [
  { slug: 'figma', name: 'Figma', version: '0.9.2' },
  { slug: 'presale-kit', name: 'Presale kit', version: '1.4.0' },
];

describe('PluginCatalogComponent', () => {
  let fixture: ComponentFixture<PluginCatalogComponent>;
  let mockTauri: MockTauriService;
  let enabledIn: Record<string, string[]>;
  let installed: Installed[];

  beforeEach(async () => {
    installed = [...PLUGINS];
    enabledIn = { figma: ['speedwave', 'resql'], 'presale-kit': ['resql'] };
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_plugins':
          return {
            plugins: installed.map((plugin) => ({
              ...plugin,
              enabled: (enabledIn[plugin.slug] ?? []).includes(String(args?.['project'])),
            })),
          };
        case 'remove_plugin':
          installed = installed.filter((plugin) => plugin.slug !== args?.['slug']);
          return null;
        default:
          return undefined;
      }
    };

    await TestBed.configureTestingModule({
      imports: [PluginCatalogComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }],
    }).compileComponents();

    const projectState = TestBed.inject(ProjectStateService);
    projectState.projects.set([
      { name: 'speedwave', dir: '/a' },
      { name: 'resql', dir: '/b' },
      { name: 'presale', dir: '/c' },
    ]);
    vi.spyOn(TestBed.inject(PendingChangesService), 'refresh').mockResolvedValue();

    fixture = TestBed.createComponent(PluginCatalogComponent);
    await show();
  });

  async function show(): Promise<void> {
    fixture.detectChanges();
    await new Promise((resolve) => setTimeout(resolve));
    fixture.detectChanges();
  }

  function text(testId: string): string {
    return (fixture.nativeElement.querySelector(`[data-testid="${testId}"]`)?.textContent ?? '')
      .replace(/\s+/g, ' ')
      .trim();
  }

  function click(testId: string): void {
    (fixture.nativeElement.querySelector(`[data-testid="${testId}"]`) as HTMLElement).click();
    fixture.detectChanges();
  }

  it('lists the installed plugins with name and version', () => {
    expect(text('plugin-catalog-row-figma')).toContain('Figma');
    expect(text('plugin-catalog-row-figma')).toContain('v0.9.2');
    expect(text('plugin-catalog-row-presale-kit')).toContain('Presale kit');
  });

  it('counts the projects where a plugin is enabled', () => {
    expect(text('plugin-catalog-count-figma')).toBe('2 of 3 projects');
    expect(text('plugin-catalog-count-presale-kit')).toBe('1 of 3 projects');
  });

  it('reads the plugins of every registered project once', () => {
    const invoked = vi.spyOn(mockTauri, 'invoke');

    TestBed.inject(ProjectStateService).projects.update((list) => [...list]);
    fixture.detectChanges();

    const projects = invoked.mock.calls
      .filter(([cmd]) => cmd === 'get_plugins')
      .map(([, args]) => (args as { project: string }).project);
    expect(projects).toEqual(['speedwave', 'resql', 'presale']);
  });

  it('shows an empty state without installed plugins', async () => {
    installed = [];
    TestBed.inject(ProjectStateService).projects.update((list) => [...list]);
    await show();

    expect(text('plugin-catalog-empty')).toBe('No plugins installed.');
  });

  describe('removal', () => {
    it('states the number of projects before removing a plugin enabled in two', () => {
      click('plugin-catalog-remove-figma');

      expect(text('plugin-catalog-confirm-text-figma')).toBe(
        'Remove Figma from this computer? It is enabled in 2 projects. Removing it removes it from all projects.'
      );
    });

    it('uses the singular for one project', () => {
      click('plugin-catalog-remove-presale-kit');

      expect(text('plugin-catalog-confirm-text-presale-kit')).toBe(
        'Remove Presale kit from this computer? It is enabled in 1 project. Removing it removes it from all projects.'
      );
    });

    it('says so when no project enables the plugin', async () => {
      enabledIn = {};
      TestBed.inject(ProjectStateService).projects.update((list) => [...list]);
      await show();

      click('plugin-catalog-remove-figma');

      expect(text('plugin-catalog-confirm-text-figma')).toBe(
        'Remove Figma from this computer? It is not enabled in any project.'
      );
    });

    it('removes nothing before the confirmation and nothing after Cancel', () => {
      const invoked = vi.spyOn(mockTauri, 'invoke');

      click('plugin-catalog-remove-figma');
      click('plugin-catalog-confirm-no-figma');

      expect(invoked).not.toHaveBeenCalledWith('remove_plugin', expect.anything());
      expect(
        fixture.nativeElement.querySelector('[data-testid="plugin-catalog-confirm-figma"]')
      ).toBeNull();
    });

    it('removes the plugin once for the whole app and refreshes the list', async () => {
      const invoked = vi.spyOn(mockTauri, 'invoke');
      const refresh = TestBed.inject(PendingChangesService).refresh;

      click('plugin-catalog-remove-figma');
      click('plugin-catalog-confirm-yes-figma');
      await show();

      const removals = invoked.mock.calls.filter(([cmd]) => cmd === 'remove_plugin');
      expect(removals).toEqual([['remove_plugin', { slug: 'figma' }]]);
      expect(refresh).toHaveBeenCalled();
      expect(
        fixture.nativeElement.querySelector('[data-testid="plugin-catalog-row-figma"]')
      ).toBeNull();
      expect(text('plugin-catalog-row-presale-kit')).toContain('Presale kit');
    });

    it('reports a failed removal and keeps the plugin listed', async () => {
      const errors: string[] = [];
      fixture.componentInstance.errorOccurred.subscribe((message) => errors.push(message));
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd, args) => {
        if (cmd === 'remove_plugin') throw new Error('image is in use');
        return base(cmd, args);
      };

      click('plugin-catalog-remove-figma');
      click('plugin-catalog-confirm-yes-figma');
      await show();

      expect(errors).toContain('image is in use');
      expect(
        fixture.nativeElement.querySelector('[data-testid="plugin-catalog-row-figma"]')
      ).not.toBeNull();
    });
  });
});
