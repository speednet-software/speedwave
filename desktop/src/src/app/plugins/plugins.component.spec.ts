import { describe, it, expect, vi, beforeEach, afterEach, type MockInstance } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { Router } from '@angular/router';
import { PluginsComponent } from './plugins.component';
import { TauriService } from '../services/tauri.service';
import { ProjectStateService } from '../services/project-state.service';
import { PendingChangesService } from '../services/pending-changes.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { createDeferred } from '../testing/deferred';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));
import { open } from '@tauri-apps/plugin-dialog';
const openMock = vi.mocked(open);

const MOCK_PLUGINS = {
  plugins: [
    {
      slug: 'example-plugin',
      name: 'Example Plugin CRM',
      service_id: 'example-plugin',
      version: '1.2.0',
      description: 'CRM integration',
      enabled: true,
      configured: true,
      auth_fields: [
        {
          key: 'api_key',
          label: 'API Key',
          field_type: 'password',
          placeholder: 'Enter key',
          is_secret: true,
          required: true,
        },
      ],
      current_values: {},
      configured_fields: [],
      token_mount: 'ro',
      settings_schema: null,
      requires_integrations: [],
      verification_status: 'verified',
      has_host_bridge: false,
    },
    {
      slug: 'my-commands',
      name: 'Custom Commands',
      service_id: null,
      version: '0.1.0',
      description: 'Extra commands',
      enabled: false,
      configured: true,
      auth_fields: [],
      current_values: {},
      configured_fields: [],
      token_mount: 'ro',
      settings_schema: null,
      requires_integrations: [],
      verification_status: 'verified',
      has_host_bridge: false,
    },
  ],
};

function cloneMockPlugins(): typeof MOCK_PLUGINS {
  return JSON.parse(JSON.stringify(MOCK_PLUGINS));
}

function setupMockTauri(mockTauri: MockTauriService): void {
  mockTauri.invokeHandler = async (cmd: string) => {
    switch (cmd) {
      case 'list_projects':
        return {
          projects: [{ name: 'test-project', dir: '/tmp/test' }],
          default_project: 'test-project',
        };
      case 'get_plugins':
        return cloneMockPlugins();
      default:
        return undefined;
    }
  };
}

describe('PluginsComponent', () => {
  let component: PluginsComponent;
  let fixture: ComponentFixture<PluginsComponent>;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;
  let refreshSpy: MockInstance<PendingChangesService['refresh']>;

  beforeEach(async () => {
    openMock.mockReset();

    mockTauri = new MockTauriService();
    setupMockTauri(mockTauri);

    await TestBed.configureTestingModule({
      imports: [PluginsComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }, provideRouter([])],
    }).compileComponents();

    projectState = TestBed.inject(ProjectStateService);
    projectState.viewProject.set('test-project');
    projectState.setStatus(projectState.viewProject() ?? '', 'ready');
    refreshSpy = vi.spyOn(TestBed.inject(PendingChangesService), 'refresh').mockResolvedValue();

    fixture = TestBed.createComponent(PluginsComponent);
    component = fixture.componentInstance;
  });

  afterEach(() => {
    component.ngOnDestroy();
  });

  it('should create', () => {
    expect(component).toBeTruthy();
  });

  it('does not mount its own pending changes bar', async () => {
    fixture.detectChanges();
    await fixture.whenStable();
    expect(fixture.nativeElement.querySelector('app-pending-changes-bar')).toBeNull();
  });

  it('should load active project and plugins on init', async () => {
    await component.ngOnInit();
    expect(component.activeProject).toBe('test-project');
    expect(component.plugins).toHaveLength(2);
  });

  it('should set error when loadPlugins fails', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects') return { projects: [], default_project: 'test' };
      if (cmd === 'get_plugins') throw new Error('network error');
      return undefined;
    };
    await component.ngOnInit();
    expect(component.error).toBe('network error');
  });

  it('should not load plugins without active project', async () => {
    const projectState = TestBed.inject(ProjectStateService);
    projectState.viewProject.set(null);
    const invokeSpy = vi.spyOn(mockTauri, 'invoke');
    await component.ngOnInit();
    expect(invokeSpy).not.toHaveBeenCalledWith('get_plugins', expect.anything());
  });

  describe('toggleExpand()', () => {
    it('expands a plugin', () => {
      component.toggleExpand('example-plugin');
      expect(component.expandedPlugin).toBe('example-plugin');
    });

    it('collapses an already expanded plugin', () => {
      component.expandedPlugin = 'example-plugin';
      component.toggleExpand('example-plugin');
      expect(component.expandedPlugin).toBeNull();
    });

    it('switches to a different plugin', () => {
      component.expandedPlugin = 'example-plugin';
      component.toggleExpand('my-commands');
      expect(component.expandedPlugin).toBe('my-commands');
    });
  });

  describe('handleTogglePlugin()', () => {
    it('sets enabled and refreshes the pending changes', async () => {
      await component.ngOnInit();
      const event = { target: { checked: false } } as unknown as Event;
      await component.handleTogglePlugin({ plugin: component.plugins[0], event });
      expect(component.plugins[0].enabled).toBe(false);
      expect(refreshSpy).toHaveBeenCalledWith();
    });

    it('invokes set_plugin_enabled', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const event = { target: { checked: true } } as unknown as Event;
      await component.handleTogglePlugin({ plugin: component.plugins[0], event });
      expect(invokeSpy).toHaveBeenCalledWith('set_plugin_enabled', {
        project: 'test-project',
        serviceId: 'example-plugin',
        enabled: true,
      });
    });

    it('uses slug as serviceId for plugin without service_id', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const event = { target: { checked: true } } as unknown as Event;
      await component.handleTogglePlugin({ plugin: component.plugins[1], event });
      expect(invokeSpy).toHaveBeenCalledWith('set_plugin_enabled', {
        project: 'test-project',
        serviceId: 'my-commands',
        enabled: true,
      });
    });

    it('reverts checkbox on error', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_plugin_enabled') throw new Error('failed');
        return undefined;
      };
      const target = { checked: true };
      const event = { target } as unknown as Event;
      await component.handleTogglePlugin({ plugin: component.plugins[0], event });
      expect(target.checked).toBe(false);
      expect(component.error).toBe('failed');
    });
  });

  describe('handleSaveCredentials()', () => {
    it('invokes save_plugin_credentials and reloads', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleSaveCredentials({
        plugin: component.plugins[0],
        credentials: { api_key: 'secret-123' },
      });
      expect(invokeSpy).toHaveBeenCalledWith('save_plugin_credentials', {
        project: 'test-project',
        slug: 'example-plugin',
        credentials: { api_key: 'secret-123' },
      });
      expect(refreshSpy).toHaveBeenCalledWith();
    });

    it('auto-enables plugin after save when configured and not enabled', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_projects')
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            default_project: 'test-project',
          };
        if (cmd === 'get_plugins')
          return {
            plugins: [
              {
                ...cloneMockPlugins().plugins[0],
                configured: true,
                enabled: false,
              },
              cloneMockPlugins().plugins[1],
            ],
          };
        return undefined;
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleSaveCredentials({
        plugin: component.plugins[0],
        credentials: { api_key: 'secret-123' },
      });
      expect(invokeSpy).toHaveBeenCalledWith('set_plugin_enabled', {
        project: 'test-project',
        serviceId: 'example-plugin',
        enabled: true,
      });
    });

    it('sets error on failure', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'save_plugin_credentials') throw new Error('save failed');
        return undefined;
      };
      await component.handleSaveCredentials({
        plugin: component.plugins[0],
        credentials: { api_key: 'secret-123' },
      });
      expect(component.error).toBe('save failed');
    });
  });

  describe('handleSaveCredentials() ordering', () => {
    it('calls set_plugin_enabled before refreshing the pending changes', async () => {
      await component.ngOnInit();
      const callLog: string[] = [];

      mockTauri.invokeHandler = async (cmd: string) => {
        callLog.push(cmd);
        if (cmd === 'get_plugins')
          return {
            plugins: [
              { ...cloneMockPlugins().plugins[0], configured: true, enabled: false },
              cloneMockPlugins().plugins[1],
            ],
          };
        return undefined;
      };

      refreshSpy.mockImplementation(async () => {
        callLog.push('refresh');
      });

      await component.handleSaveCredentials({
        plugin: component.plugins[0],
        credentials: { api_key: 'secret' },
      });

      const enableIdx = callLog.indexOf('set_plugin_enabled');
      const refreshIdx = callLog.indexOf('refresh');
      expect(enableIdx).toBeGreaterThanOrEqual(0);
      expect(refreshIdx).toBeGreaterThanOrEqual(0);
      expect(enableIdx).toBeLessThan(refreshIdx);
    });

    it('does not refresh the pending changes when save_plugin_credentials fails', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'save_plugin_credentials') throw new Error('save failed');
        return undefined;
      };
      refreshSpy.mockClear();
      await component.handleSaveCredentials({
        plugin: component.plugins[0],
        credentials: { api_key: 'key' },
      });
      expect(refreshSpy).not.toHaveBeenCalled();
    });
  });

  describe('handleDeleteCredentials()', () => {
    it('invokes delete_plugin_credentials and refreshes the pending changes', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleDeleteCredentials(component.plugins[0]);
      expect(invokeSpy).toHaveBeenCalledWith('delete_plugin_credentials', {
        project: 'test-project',
        slug: 'example-plugin',
      });
      expect(refreshSpy).toHaveBeenCalledWith();
    });

    it('sets error on failure', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'delete_plugin_credentials') throw new Error('delete failed');
        return undefined;
      };
      await component.handleDeleteCredentials(component.plugins[0]);
      expect(component.error).toBe('delete failed');
    });
  });

  describe('handleRemovePlugin()', () => {
    it('invokes remove_plugin and shows success', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleRemovePlugin(component.plugins[0]);
      expect(invokeSpy).toHaveBeenCalledWith('remove_plugin', { slug: 'example-plugin' });
      expect(component.success).toContain('Example Plugin CRM');
      expect(refreshSpy).toHaveBeenCalledWith();
    });

    it('sets error on failure', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'remove_plugin') throw new Error('remove failed');
        return undefined;
      };
      await component.handleRemovePlugin(component.plugins[0]);
      expect(component.error).toBe('remove failed');
    });
  });

  describe('installPlugin()', () => {
    /** Peeks an MCP plugin (with `service_id`) and installs successfully. */
    function defaultInstallHandler(): (cmd: string) => Promise<unknown> {
      return async (cmd: string) => {
        if (cmd === 'peek_plugin_manifest')
          return { slug: 'example-plugin', name: 'example-plugin', has_service_id: true };
        if (cmd === 'install_plugin') return 'Plugin installed';
        if (cmd === 'list_projects')
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            default_project: 'test-project',
          };
        if (cmd === 'get_plugins') return cloneMockPlugins();
        return undefined;
      };
    }

    it('installs into the project the view shows, not the default project', async () => {
      await component.ngOnInit();
      projectState.defaultProject.set('test-project');
      projectState.viewProject.set('resql');
      openMock.mockResolvedValue('/tmp/example-plugin-1.0.0.zip');
      mockTauri.invokeHandler = defaultInstallHandler();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.installPlugin();

      const installs = invokeSpy.mock.calls.filter(([cmd]) => cmd === 'install_plugin');
      expect(installs).toEqual([
        ['install_plugin', { zipPath: '/tmp/example-plugin-1.0.0.zip', project: 'resql' }],
      ]);
    });

    it('peeks the manifest then invokes install_plugin', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue('/tmp/example-plugin-1.0.0.zip');
      mockTauri.invokeHandler = defaultInstallHandler();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.installPlugin();
      expect(invokeSpy).toHaveBeenCalledWith('peek_plugin_manifest', {
        zipPath: '/tmp/example-plugin-1.0.0.zip',
      });
      expect(invokeSpy).toHaveBeenCalledWith('install_plugin', {
        zipPath: '/tmp/example-plugin-1.0.0.zip',
        project: 'test-project',
      });
      expect(component.success).toBe('Plugin installed');
      expect(refreshSpy).toHaveBeenCalledWith();
    });

    it('does nothing when dialog is cancelled', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue(null);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.installPlugin();
      expect(invokeSpy).not.toHaveBeenCalledWith('install_plugin', expect.anything());
      expect(component.installing).toBe(false);
    });

    it('sets error on install failure', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue('/tmp/bad.zip');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'peek_plugin_manifest')
          return { slug: 'bad', name: 'bad', has_service_id: true };
        if (cmd === 'install_plugin') throw new Error('signature invalid');
        return undefined;
      };
      await component.installPlugin();
      expect(component.error).toBe('signature invalid');
      expect(component.installing).toBe(false);
    });

    it('sets error when peek_plugin_manifest fails (e.g. corrupt ZIP)', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue('/tmp/bad.zip');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'peek_plugin_manifest') throw new Error('not a zip');
        return undefined;
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.installPlugin();
      expect(component.error).toBe('not a zip');
      expect(invokeSpy).not.toHaveBeenCalledWith('install_plugin', expect.anything());
      expect(component.installing).toBe(false);
    });

    it('renders 2 steps for a resource-only plugin', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue('/tmp/skills.zip');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'peek_plugin_manifest')
          return { slug: 'skills', name: 'skills', has_service_id: false };
        if (cmd === 'install_plugin') return 'Plugin installed';
        if (cmd === 'list_projects')
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            default_project: 'test-project',
          };
        if (cmd === 'get_plugins') return cloneMockPlugins();
        return undefined;
      };
      await component.installPlugin();
      const steps = component.installSteps();
      expect(steps.map((s) => s.id)).toEqual(['verifying', 'extracting']);
    });

    it('maps phase events to step status transitions', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue('/tmp/example-plugin.zip');
      const pendingInstall = createDeferred<string>();
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'peek_plugin_manifest')
          return Promise.resolve({
            slug: 'example-plugin',
            name: 'example-plugin',
            has_service_id: true,
          });
        if (cmd === 'install_plugin') return pendingInstall.promise;
        if (cmd === 'get_plugins') return Promise.resolve(cloneMockPlugins());
        return Promise.resolve(undefined);
      };

      const promise = component.installPlugin();
      await new Promise((r) => setTimeout(r, 0));
      await new Promise((r) => setTimeout(r, 0));

      mockTauri.dispatchEvent('plugin_install_status', {
        phase: 'verifying',
        message: 'Verifying signature',
      });
      expect(component.installSteps().find((s) => s.id === 'verifying')?.status).toBe('active');
      mockTauri.dispatchEvent('plugin_install_status', {
        phase: 'extracting',
        message: 'Extracting archive',
      });
      expect(component.installSteps().find((s) => s.id === 'verifying')?.status).toBe('done');
      expect(component.installSteps().find((s) => s.id === 'extracting')?.status).toBe('active');

      pendingInstall.resolve('Plugin installed');
      await promise;
    });

    it('marks the active step as error and sets installError on phase=failed', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue('/tmp/bad.zip');
      const pendingInstall = createDeferred<string>();
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'peek_plugin_manifest')
          return Promise.resolve({
            slug: 'bad',
            name: 'bad',
            has_service_id: true,
          });
        if (cmd === 'install_plugin') return pendingInstall.promise;
        return Promise.resolve(undefined);
      };

      const promise = component.installPlugin();
      await new Promise((r) => setTimeout(r, 0));
      await new Promise((r) => setTimeout(r, 0));

      mockTauri.dispatchEvent('plugin_install_status', {
        phase: 'verifying',
        message: 'Verifying signature',
      });
      mockTauri.dispatchEvent('plugin_install_status', {
        phase: 'failed',
        message: 'Signature verification failed',
        error: 'bad signature: invalid format',
      });

      expect(component.installSteps().find((s) => s.id === 'verifying')?.status).toBe('error');
      expect(component.installError()).toBe('bad signature: invalid format');

      pendingInstall.reject(new Error('signature invalid'));
      await promise;
    });
  });

  describe('install overlay', () => {
    it('shows overlay during installPlugin() and hides after completion', async () => {
      await component.ngOnInit();
      openMock.mockResolvedValue('/tmp/plugin.zip');

      const pendingInstall = createDeferred<string>();
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'peek_plugin_manifest') {
          return Promise.resolve({
            slug: 'plugin',
            name: 'plugin',
            has_service_id: true,
          });
        }
        if (cmd === 'install_plugin') return pendingInstall.promise;
        if (cmd === 'get_plugins') return Promise.resolve(cloneMockPlugins());
        if (cmd === 'list_projects')
          return Promise.resolve({
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            default_project: 'test-project',
          });
        return Promise.resolve(undefined);
      };

      const promise = component.installPlugin();
      await new Promise((r) => setTimeout(r, 0));
      await new Promise((r) => setTimeout(r, 0));
      fixture.detectChanges();

      const overlay = fixture.nativeElement.querySelector(
        '[data-testid="plugins-install-overlay"]'
      );
      expect(overlay).not.toBeNull();
      expect(overlay.textContent).toContain('Installing plugin');

      pendingInstall.resolve('Plugin installed');
      await promise;
      fixture.detectChanges();

      const overlayAfter = fixture.nativeElement.querySelector(
        '[data-testid="plugins-install-overlay"]'
      );
      expect(overlayAfter).toBeNull();
    });

    it('does not show overlay when not installing', async () => {
      await component.ngOnInit();
      fixture.detectChanges();

      const overlay = fixture.nativeElement.querySelector(
        '[data-testid="plugins-install-overlay"]'
      );
      expect(overlay).toBeNull();
    });
  });

  describe('viewed project change', () => {
    it('reloads the plugins of the newly viewed project', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await component.ngOnInit();
      expect(component.activeProject).toBe('test-project');

      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'other-project', dir: '/tmp/other' }],
              default_project: 'other-project',
            };
          case 'get_plugins':
            return { plugins: [] };
          default:
            return undefined;
        }
      };

      projectState.setViewProject('other-project');
      await fixture.whenStable();
      expect(component.activeProject).toBe('other-project');
      expect(component.plugins).toHaveLength(0);
    });

    it('cleans up project ready listener on destroy', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await component.ngOnInit();

      expect(
        (component as unknown as { unsubProjectReady: unknown })['unsubProjectReady']
      ).not.toBeNull();

      component.ngOnDestroy();

      expect(
        (component as unknown as { unsubProjectReady: unknown })['unsubProjectReady']
      ).toBeNull();
    });
  });

  describe('navigateToPlugin()', () => {
    it('navigates to plugin detail route', () => {
      const router = TestBed.inject(Router);
      const spy = vi.spyOn(router, 'navigate');
      component.navigateToPlugin('example-plugin');
      expect(spy).toHaveBeenCalledWith(['/plugins', 'example-plugin']);
    });
  });

  describe('empty state', () => {
    it('shows empty state when no plugins installed', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              default_project: 'test-project',
            };
          case 'get_plugins':
            return { plugins: [] };
          default:
            return undefined;
        }
      };
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const emptyState = fixture.nativeElement.querySelector('[data-testid="empty-state"]');
      expect(emptyState).not.toBeNull();
      expect(emptyState.textContent).toContain('No plugins installed');
    });
  });

  describe('terminal-minimal table layout', () => {
    it('renders the view-title page heading and project pill in the header', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const title = fixture.nativeElement.querySelector('[data-testid="plugins-title"]');
      expect(title).not.toBeNull();
      expect(title.textContent).toContain('Installed plugins');
      expect(title.classList.contains('view-title')).toBe(true);
      const pill = fixture.nativeElement.querySelector('app-project-pill');
      expect(pill).not.toBeNull();
    });

    it('renders one table row per plugin with name, type pill, version, and signed pill', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const rows = fixture.nativeElement.querySelectorAll('tbody tr');
      expect(rows.length).toBe(component.plugins.length);

      const examplePluginRow = fixture.nativeElement.querySelector(
        '[data-testid="plugins-row-example-plugin"]'
      );
      expect(examplePluginRow).not.toBeNull();
      const type = examplePluginRow.querySelector('[data-testid="plugins-row-type"]');
      expect(type).not.toBeNull();
      expect(type.textContent.trim()).toBe('mcp');
      const ver = examplePluginRow.querySelector('[data-testid="plugins-row-ver"]');
      expect(ver).not.toBeNull();
      expect(ver.textContent.trim()).toContain('v1.2.0');
      const signed = examplePluginRow.querySelector('[data-testid="plugins-row-signed"]');
      expect(signed).not.toBeNull();
      expect(signed.textContent).toContain('ed25519');
    });

    it('resource plugins (no service_id) render the neutral resource pill', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const row = fixture.nativeElement.querySelector('[data-testid="plugins-row-my-commands"]');
      expect(row).not.toBeNull();
      const type = row.querySelector('[data-testid="plugins-row-type"]');
      expect(type.textContent.trim()).toBe('resource');
    });

    it('clicking a row navigates to /plugins/<slug>', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const router = TestBed.inject(Router);
      const spy = vi.spyOn(router, 'navigate').mockResolvedValue(true);
      const row = fixture.nativeElement.querySelector('[data-testid="plugins-row-example-plugin"]');
      row.click();
      expect(spy).toHaveBeenCalledWith(['/plugins', 'example-plugin']);
    });

    it('row toggle flips enabled state and stops propagation (no navigation)', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const router = TestBed.inject(Router);
      const navSpy = vi.spyOn(router, 'navigate').mockResolvedValue(true);
      const target = component.plugins[0];
      const before = target.enabled;
      await component.onRowToggle(target, new MouseEvent('click'));
      expect(target.enabled).toBe(!before);
      expect(navSpy).not.toHaveBeenCalled();
    });
  });

  describe('unverified plugin row', () => {
    function setupWithUnverifiedPlugin(): void {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              default_project: 'test-project',
            };
          case 'get_plugins':
            return {
              plugins: [
                {
                  slug: 'tampered',
                  name: 'Tampered Plugin',
                  service_id: 'tampered',
                  version: '1.0.0',
                  description: 'modified after install',
                  enabled: false,
                  configured: true,
                  auth_fields: [],
                  current_values: {},
                  configured_fields: [],
                  token_mount: 'ro',
                  settings_schema: null,
                  requires_integrations: [],
                  verification_status: 'invalid_signature',
                  verification_error: 'Ed25519 verification failed',
                  has_host_bridge: false,
                },
              ],
            };
          default:
            return undefined;
        }
      };
    }

    it('renders the red pill with the verification error and disables the toggle', async () => {
      setupWithUnverifiedPlugin();
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();

      const pill = fixture.nativeElement.querySelector(
        '[data-testid="plugins-row-unverified-tampered"]'
      );
      expect(pill).not.toBeNull();
      expect(pill.classList.contains('red')).toBe(true);
      expect(pill.getAttribute('title')).toBe('Ed25519 verification failed');
      expect(fixture.nativeElement.querySelector('[data-testid="plugins-row-signed"]')).toBeNull();

      const toggle = fixture.nativeElement.querySelector(
        '[data-testid="plugins-row-toggle-tampered"]'
      );
      expect(toggle).not.toBeNull();
      expect(toggle.disabled).toBe(true);
      expect(toggle.getAttribute('title')).toContain('Ed25519 verification failed');
    });

    it('isVerified() returns false for a non-verified status', async () => {
      setupWithUnverifiedPlugin();
      await component.ngOnInit();
      expect(component.isVerified(component.plugins[0])).toBe(false);
    });
  });
});
