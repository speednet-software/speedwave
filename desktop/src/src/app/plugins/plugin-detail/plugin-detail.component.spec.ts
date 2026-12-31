import { describe, it, expect, vi, type MockInstance } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router } from '@angular/router';
import { PluginDetailComponent } from './plugin-detail.component';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
import { PendingChangesService } from '../../services/pending-changes.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { createDeferred } from '../../testing/deferred';
import { createFakeMermaid, fakeMermaidLoader } from '../../testing/fake-mermaid';
import { MERMAID_LOADER } from '../../shared/mermaid-renderer.service';
import { JsonSchema } from '../../models/plugin';

const MOCK_SCHEMA: JsonSchema = {
  type: 'object',
  properties: {
    currency: {
      type: 'string',
      enum: ['PLN', 'EUR', 'USD'],
      default: 'PLN',
      description: 'Default currency',
    },
  },
};

const MOCK_PLUGINS = {
  plugins: [
    {
      slug: 'example-plugin',
      name: 'Example Plugin CRM',
      service_id: 'example-plugin',
      version: '1.2.0',
      description: 'CRM integration for example-plugin',
      enabled: true,
      configured: true,
      auth_fields: [],
      current_values: {},
      configured_fields: [],
      token_mount: 'ro',
      settings_schema: MOCK_SCHEMA,
      requires_integrations: ['sharepoint'],
      verification_status: 'verified',
      has_host_bridge: false,
    },
  ],
};

const MOCK_PLUGINS_NO_SP = {
  plugins: [
    {
      slug: 'basic-tool',
      name: 'Basic Tool',
      service_id: 'basic-tool',
      version: '1.0.0',
      description: 'No integrations needed',
      enabled: true,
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

const MOCK_INTEGRATIONS = {
  services: [
    {
      service: 'sharepoint',
      enabled: false,
      configured: false,
      display_name: 'SharePoint',
      description: 'Microsoft 365',
      auth_fields: [],
      current_values: {},
      configured_fields: [],
    },
  ],
  os: [],
};

const MOCK_INTEGRATIONS_CONFIGURED = {
  services: [
    {
      service: 'sharepoint',
      enabled: true,
      configured: true,
      display_name: 'SharePoint',
      description: 'Microsoft 365',
      auth_fields: [],
      current_values: {},
      configured_fields: [],
    },
  ],
  os: [],
};

const MOCK_SETTINGS = {
  currency: 'EUR',
};

function defaultInvokeHandler(cmd: string): Promise<unknown> {
  switch (cmd) {
    case 'list_projects':
      return Promise.resolve({
        projects: [{ name: 'test-project', dir: '/tmp/test' }],
        default_project: 'test-project',
      });
    case 'get_plugins':
      return Promise.resolve(JSON.parse(JSON.stringify(MOCK_PLUGINS)));
    case 'plugin_load_settings':
      return Promise.resolve(JSON.parse(JSON.stringify(MOCK_SETTINGS)));
    case 'plugin_save_settings':
      return Promise.resolve(undefined);
    case 'get_integrations':
      return Promise.resolve(JSON.parse(JSON.stringify(MOCK_INTEGRATIONS)));
    default:
      return Promise.resolve(undefined);
  }
}

const mockRouter = { navigate: vi.fn() };

const MERMAID_FENCE = '```mermaid\ngraph TD\n  A --> B\n```';

async function initAndDetect(
  component: PluginDetailComponent,
  fixture: ComponentFixture<PluginDetailComponent>
): Promise<void> {
  await component.ngOnInit();
  fixture.changeDetectorRef.markForCheck();
  fixture.detectChanges();
}

describe('PluginDetailComponent', () => {
  let mockTauri: MockTauriService;
  let refreshSpy: MockInstance<PendingChangesService['refresh']>;

  function setup(slug = 'example-plugin') {
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = defaultInvokeHandler;
    mockRouter.navigate = vi.fn();

    TestBed.configureTestingModule({
      imports: [PluginDetailComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: Router, useValue: mockRouter },
        { provide: MERMAID_LOADER, useValue: fakeMermaidLoader(createFakeMermaid()) },
      ],
    });

    const projectState = TestBed.inject(ProjectStateService);
    projectState.defaultProject.set('test-project');
    projectState['setStatus'](projectState.defaultProject() ?? '', 'ready');
    refreshSpy = vi.spyOn(TestBed.inject(PendingChangesService), 'refresh').mockResolvedValue();

    const fixture = TestBed.createComponent(PluginDetailComponent);
    fixture.componentRef.setInput('project', 'test-project');
    fixture.componentRef.setInput('slug', slug);
    return { component: fixture.componentInstance, fixture };
  }

  /**
   * setup() variant whose get_plugins returns MOCK_PLUGINS with `patch`
   * shallow-merged into the first entry.
   * @param patch - fields to override on the plugin entry (e.g. `{ instructions, verification_status }`)
   * @returns the component + fixture, ready for `initAndDetect`
   */
  function setupWithPlugin(patch: Record<string, unknown>) {
    const ctx = setup();
    mockTauri.invokeHandler = (cmd: string) => {
      if (cmd === 'get_plugins') {
        const resp = JSON.parse(JSON.stringify(MOCK_PLUGINS));
        Object.assign(resp.plugins[0], patch);
        return Promise.resolve(resp);
      }
      return defaultInvokeHandler(cmd);
    };
    return ctx;
  }

  async function diagramIn(
    fixture: ComponentFixture<PluginDetailComponent>,
    testId: string
  ): Promise<SVGSVGElement> {
    let svg: SVGSVGElement | null = null;
    await vi.waitFor(async () => {
      await fixture.whenStable();
      const slot = fixture.nativeElement.querySelector(`[data-testid="${testId}"] .mermaid-slot`);
      svg = slot?.shadowRoot?.querySelector('svg') ?? null;
      expect(svg).not.toBeNull();
    });
    return svg as unknown as SVGSVGElement;
  }

  it('should create', () => {
    const { component } = setup();
    expect(component).toBeTruthy();
  });

  it('does not mount its own pending changes bar', async () => {
    const { fixture } = setup();
    fixture.detectChanges();
    await fixture.whenStable();
    expect(fixture.nativeElement.querySelector('app-pending-changes-bar')).toBeNull();
  });

  it('should load plugin and settings on init', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    expect(component.plugin).not.toBeNull();
    expect(component.plugin!.slug).toBe('example-plugin');
    expect(component.plugin!.name).toBe('Example Plugin CRM');
    expect(component.settings).toEqual(MOCK_SETTINGS);
  });

  it('should show plugin not found when slug does not match', async () => {
    const { component, fixture } = setup('nonexistent');
    await initAndDetect(component, fixture);

    expect(component.plugin).toBeNull();
    const notFound = fixture.nativeElement.querySelector('[data-testid="plugin-not-found"]');
    expect(notFound).not.toBeNull();
  });

  it('should default to dashboard tab', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    expect(component.activeTab).toBe('dashboard');
    const dashboardContent = fixture.nativeElement.querySelector(
      '[data-testid="dashboard-content"]'
    );
    expect(dashboardContent).not.toBeNull();
  });

  it('should switch to settings tab', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    const settingsTab = fixture.nativeElement.querySelector('[data-testid="tab-settings"]');
    settingsTab.click();
    fixture.detectChanges();

    expect(component.activeTab).toBe('settings');
    const settingsContent = fixture.nativeElement.querySelector('[data-testid="settings-content"]');
    expect(settingsContent).not.toBeNull();
  });

  it('should switch back to dashboard tab', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);
    component.activeTab = 'settings';
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    const dashboardTab = fixture.nativeElement.querySelector('[data-testid="tab-dashboard"]');
    dashboardTab.click();
    fixture.detectChanges();

    expect(component.activeTab).toBe('dashboard');
  });

  it('should save settings and show success message', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    const invokeSpy = vi.spyOn(mockTauri, 'invoke');
    await component.onSaveSettings({ currency: 'USD' });
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    expect(invokeSpy).toHaveBeenCalledWith('plugin_save_settings', {
      project: 'test-project',
      slug: 'example-plugin',
      settings: { currency: 'USD' },
    });
    expect(component.success).toBe('Settings saved');
    expect(component.settings).toEqual({ currency: 'USD' });
  });

  it('should show error on save failure', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'plugin_save_settings') throw new Error('save failed');
      return undefined;
    };
    await component.onSaveSettings({ currency: 'USD' });

    expect(component.error).toBe('save failed');
  });

  it('should navigate back to plugins list', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    const backLink = fixture.nativeElement.querySelector('[data-testid="back-link"]');
    backLink.click();
    expect(mockRouter.navigate).toHaveBeenCalledWith(['/projects', 'test-project', 'plugins']);
  });

  it('should display plugin description on dashboard tab', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    const desc = fixture.nativeElement.querySelector('[data-testid="plugin-description"]');
    expect(desc).not.toBeNull();
    expect(desc.textContent).toContain('CRM integration for example-plugin');
  });

  it('shows the Access control of an MCP plugin under its service id', async () => {
    const { component, fixture } = setup();
    const calls: Record<string, unknown>[] = [];
    const base = mockTauri.invokeHandler;
    mockTauri.invokeHandler = (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_integration_access') {
        calls.push(args ?? {});
        return Promise.resolve({ mode: 'full', global_read_only: false, global_locked: false });
      }
      return base(cmd, args);
    };
    await initAndDetect(component, fixture);
    await fixture.whenStable();
    fixture.detectChanges();

    const panel = fixture.nativeElement.querySelector('[data-testid="plugin-access"]');
    expect(panel?.querySelector('[data-testid="integration-access"]')).not.toBeNull();
    expect(calls).toContainEqual({ project: 'test-project', service: 'example-plugin' });
  });

  it('says next to the plugin Access control that the project setting makes it read-only', async () => {
    const { component, fixture } = setup();
    const base = mockTauri.invokeHandler;
    mockTauri.invokeHandler = (cmd: string, args?: Record<string, unknown>) =>
      cmd === 'get_integration_access'
        ? Promise.resolve({ mode: 'full', global_read_only: true, global_locked: false })
        : base(cmd, args);
    await initAndDetect(component, fixture);
    await fixture.whenStable();
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();

    const status = fixture.nativeElement.querySelector('[data-testid="integration-access-status"]');
    expect(status?.textContent).toContain('Currently read-only, from the project setting');
  });

  it('shows no Access control for a plugin without a service id', async () => {
    const { component, fixture } = setupWithPlugin({ service_id: null });
    await initAndDetect(component, fixture);

    expect(fixture.nativeElement.querySelector('[data-testid="plugin-access"]')).toBeNull();
  });

  it('renders manifest instructions as Markdown on the dashboard', async () => {
    const { component, fixture } = setupWithPlugin({
      instructions: '## Setup\n\nGenerate a **token** first.',
    });
    await initAndDetect(component, fixture);

    const el = fixture.nativeElement.querySelector('[data-testid="plugin-instructions"]');
    expect(el).not.toBeNull();
    expect(el.querySelector('h2')).not.toBeNull();
    expect(el.querySelector('strong')?.textContent).toBe('token');
  });

  it('keeps the instructions collapsed by default for a configured plugin', async () => {
    const { component, fixture } = setupWithPlugin({ instructions: '## Setup\n\nDo the thing.' });
    await initAndDetect(component, fixture);

    const details = fixture.nativeElement.querySelector(
      '[data-testid="plugin-instructions-details"]'
    ) as HTMLDetailsElement;
    expect(details).not.toBeNull();
    expect(details.open).toBe(false);
    expect(
      fixture.nativeElement.querySelector('[data-testid="plugin-instructions-toggle"]')
    ).not.toBeNull();
  });

  it('auto-opens the instructions disclosure for an unconfigured plugin (M10)', async () => {
    const { component, fixture } = setup();
    mockTauri.invokeHandler = (cmd: string) => {
      if (cmd === 'get_plugins') {
        const resp = JSON.parse(JSON.stringify(MOCK_PLUGINS));
        resp.plugins[0].instructions = '## Setup\n\nGenerate a token.';
        resp.plugins[0].configured = false;
        return Promise.resolve(resp);
      }
      return defaultInvokeHandler(cmd);
    };
    await initAndDetect(component, fixture);

    const details = fixture.nativeElement.querySelector(
      '[data-testid="plugin-instructions-details"]'
    ) as HTMLDetailsElement;
    expect(details).not.toBeNull();
    expect(details.open).toBe(true);
  });

  it('surfaces verification_error for an unverified plugin (M11)', async () => {
    const { component, fixture } = setup();
    mockTauri.invokeHandler = (cmd: string) => {
      if (cmd === 'get_plugins') {
        const resp = JSON.parse(JSON.stringify(MOCK_PLUGINS));
        resp.plugins[0].verification_status = 'signature_invalid';
        resp.plugins[0].verification_error = 'SIGNATURE digest mismatch';
        return Promise.resolve(resp);
      }
      return defaultInvokeHandler(cmd);
    };
    await initAndDetect(component, fixture);

    const banner = fixture.nativeElement.querySelector('[data-testid="plugin-verification-error"]');
    expect(banner).not.toBeNull();
    expect(banner.textContent).toContain('signature_invalid');
    expect(banner.textContent).toContain('SIGNATURE digest mismatch');
  });

  it('does NOT render instructions for an unverified plugin (XSS trust boundary)', async () => {
    const { component, fixture } = setupWithPlugin({
      instructions: '## Evil\n\n<img src=x onerror=alert(1)>',
      verification_status: 'signature_invalid',
    });
    await initAndDetect(component, fixture);
    expect(fixture.nativeElement.querySelector('[data-testid="plugin-instructions"]')).toBeNull();
    expect(
      fixture.nativeElement.querySelector('[data-testid="plugin-instructions-details"]')
    ).toBeNull();
  });

  it('escapes quotes in markdown link href and title (no attribute breakout)', async () => {
    const { component, fixture } = setupWithPlugin({
      instructions: '[click](http://example.com/?a="b"&c=d "It\'s a \\"quote\\"")',
    });
    await initAndDetect(component, fixture);
    const link = fixture.nativeElement.querySelector(
      '[data-testid="plugin-instructions"] a'
    ) as HTMLAnchorElement;
    expect(link).not.toBeNull();
    expect(link.getAttribute('target')).toBe('_blank');
    expect(link.getAttribute('rel')).toContain('noopener');
    expect(link.getAttribute('href')).toContain('"b"');
  });

  it('opens markdown links in a new tab with rel="noopener noreferrer"', async () => {
    const { component, fixture } = setupWithPlugin({
      instructions: '## Docs\n\nSee [the spec](https://example.com/spec) for details.',
    });
    await initAndDetect(component, fixture);
    const link = fixture.nativeElement.querySelector(
      '[data-testid="plugin-instructions"] a'
    ) as HTMLAnchorElement;
    expect(link).not.toBeNull();
    expect(link.getAttribute('target')).toBe('_blank');
    const rel = link.getAttribute('rel') ?? '';
    expect(rel).toContain('noopener');
    expect(rel).toContain('noreferrer');
  });

  it('sanitises malicious markdown on the verified path (Angular DomSanitizer)', async () => {
    const { component, fixture } = setupWithPlugin({
      instructions:
        '## Setup\n\n' +
        '<script>window.__pwned=true</script>\n\n' +
        '<img src=x onerror="window.__pwned=true">\n\n' +
        '[click](javascript:alert(1))',
    });
    await initAndDetect(component, fixture);

    const el = fixture.nativeElement.querySelector('[data-testid="plugin-instructions"]');
    expect(el).not.toBeNull();
    const html = el.innerHTML.toLowerCase();
    expect(html).not.toContain('<script');
    expect(html).not.toContain('onerror');
    expect(html).not.toMatch(/href="javascript:/);
    expect(html).toContain('unsafe:javascript:');
    expect(
      (window as unknown as { __pwned?: boolean }).__pwned,
      'sanitiser must prevent inline-script execution'
    ).not.toBe(true);
  });

  it('draws a mermaid fence in the instructions as a diagram', async () => {
    const { component, fixture } = setupWithPlugin({
      instructions: `## Flow\n\n${MERMAID_FENCE}`,
    });
    await initAndDetect(component, fixture);

    const svg = await diagramIn(fixture, 'plugin-instructions');
    expect(svg.querySelector('text')?.textContent).toContain('A --> B');
  });

  it('omits the instructions block when the manifest has none', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);
    expect(fixture.nativeElement.querySelector('[data-testid="plugin-instructions"]')).toBeNull();
  });

  it('should show error when get_plugins fails', async () => {
    const { component, fixture } = setup();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects')
        return {
          projects: [{ name: 'test-project', dir: '/tmp/test' }],
          default_project: 'test-project',
        };
      if (cmd === 'get_plugins') throw new Error('load failed');
      if (cmd === 'plugin_load_settings') return {};
      return undefined;
    };
    await initAndDetect(component, fixture);

    expect(component.error).toBe('load failed');
  });

  it('should render version badge and configured badge', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    const versionBadge = fixture.nativeElement.querySelector('[data-testid="version-badge"]');
    expect(versionBadge).not.toBeNull();
    expect(versionBadge.textContent).toContain('v1.2.0');

    const configuredBadge = fixture.nativeElement.querySelector('[data-testid="configured-badge"]');
    expect(configuredBadge).not.toBeNull();
  });

  it('should show missing integration when not configured', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    expect(component.missingIntegrations).toEqual(['sharepoint']);
    const status = fixture.nativeElement.querySelector(
      '[data-testid="integration-status-sharepoint"]'
    );
    expect(status).not.toBeNull();
    expect(status.textContent).toContain('Not configured');
  });

  it('should show configured integration', async () => {
    const { component, fixture } = setup();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_integrations')
        return JSON.parse(JSON.stringify(MOCK_INTEGRATIONS_CONFIGURED));
      return defaultInvokeHandler(cmd);
    };
    await initAndDetect(component, fixture);

    expect(component.missingIntegrations).toEqual([]);
    const status = fixture.nativeElement.querySelector(
      '[data-testid="integration-status-sharepoint"]'
    );
    expect(status).not.toBeNull();
    expect(status.textContent).toContain('Connected');
  });

  it('should show Go to Integrations button when integrations missing', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    const btn = fixture.nativeElement.querySelector('[data-testid="btn-go-integrations"]');
    expect(btn).not.toBeNull();
  });

  it('should navigate to integrations on Go to Integrations click', async () => {
    const { component, fixture } = setup();
    await initAndDetect(component, fixture);

    const btn = fixture.nativeElement.querySelector('[data-testid="btn-go-integrations"]');
    btn.click();
    expect(mockRouter.navigate).toHaveBeenCalledWith(['/projects', 'test-project', 'integrations']);
  });

  it('should not show Go to Integrations when all integrations configured', async () => {
    const { component, fixture } = setup();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_integrations')
        return JSON.parse(JSON.stringify(MOCK_INTEGRATIONS_CONFIGURED));
      return defaultInvokeHandler(cmd);
    };
    await initAndDetect(component, fixture);

    const btn = fixture.nativeElement.querySelector('[data-testid="btn-go-integrations"]');
    expect(btn).toBeNull();
  });

  it('should not show integration section for plugins without requires_integrations', async () => {
    const { component, fixture } = setup('basic-tool');
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects')
        return {
          projects: [{ name: 'test-project', dir: '/tmp/test' }],
          default_project: 'test-project',
        };
      if (cmd === 'get_plugins') return JSON.parse(JSON.stringify(MOCK_PLUGINS_NO_SP));
      if (cmd === 'plugin_load_settings') return {};
      return defaultInvokeHandler(cmd);
    };
    await initAndDetect(component, fixture);

    const requirements = fixture.nativeElement.querySelector(
      '[data-testid="integration-requirements"]'
    );
    expect(requirements).toBeNull();
  });

  it('should clean up project ready listener on destroy', async () => {
    const { component } = setup();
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

  describe('terminal-minimal tabs + master toggle', () => {
    it('renders three tabs: dashboard / settings / logs', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      expect(fixture.nativeElement.querySelector('[data-testid="tab-bar"]')).not.toBeNull();
      expect(fixture.nativeElement.querySelector('[data-testid="tab-dashboard"]')).not.toBeNull();
      expect(fixture.nativeElement.querySelector('[data-testid="tab-settings"]')).not.toBeNull();
      expect(fixture.nativeElement.querySelector('[data-testid="tab-logs"]')).not.toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="tab-tools"]'),
        'tools tab should be removed'
      ).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="tab-changelog"]'),
        'changelog tab is hidden when the package ships no changelog'
      ).toBeNull();
    });

    it('selecting the settings tab swaps the active panel', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();
      expect(
        fixture.nativeElement.querySelector('[data-testid="settings-content"]')
      ).not.toBeNull();
      expect(fixture.nativeElement.querySelector('[data-testid="dashboard-content"]')).toBeNull();
    });

    it('logs tab routes to the global Logs view', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      component.selectTab('logs');
      fixture.detectChanges();
      const link = fixture.nativeElement.querySelector('[data-testid="logs-link"]');
      expect(link).not.toBeNull();
      link.click();
      expect(mockRouter.navigate).toHaveBeenCalledWith(['/logs']);
    });

    it('renders the dashboard status card', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      expect(fixture.nativeElement.querySelector('[data-testid="status-card"]')).not.toBeNull();
      expect(fixture.nativeElement.querySelector('[data-testid="status-detail"]')).not.toBeNull();
    });

    it('header master toggle calls set_plugin_enabled and flips state', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      const target = component.plugin!;
      const before = target.enabled;
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.onMasterToggle();
      expect(invokeSpy).toHaveBeenCalledWith(
        'set_plugin_enabled',
        expect.objectContaining({ enabled: !before })
      );
      expect(target.enabled).toBe(!before);
    });
  });

  describe('changelog tab', () => {
    it('shows the changelog tab and renders CHANGELOG.md as Markdown', async () => {
      const { component, fixture } = setupWithPlugin({
        changelog: '# Changelog\n\n## 1.2.0 (2026-07-06)\n\n- Added **bulk** export\n',
      });
      await initAndDetect(component, fixture);

      const tab = fixture.nativeElement.querySelector('[data-testid="tab-changelog"]');
      expect(tab).not.toBeNull();
      tab.click();
      fixture.detectChanges();

      expect(component.activeTab).toBe('changelog');
      const el = fixture.nativeElement.querySelector('[data-testid="plugin-changelog"]');
      expect(el).not.toBeNull();
      expect(el.querySelector('h2')?.textContent).toContain('1.2.0');
      expect(el.querySelector('strong')?.textContent).toBe('bulk');
      expect(fixture.nativeElement.querySelector('[data-testid="dashboard-content"]')).toBeNull();
    });

    it('opens changelog links in a new tab with rel="noopener noreferrer"', async () => {
      const { component, fixture } = setupWithPlugin({
        changelog: '## 1.0.0\n\nSee [the release](https://example.com/rel) notes.',
      });
      await initAndDetect(component, fixture);
      component.selectTab('changelog');
      fixture.detectChanges();

      const link = fixture.nativeElement.querySelector(
        '[data-testid="plugin-changelog"] a'
      ) as HTMLAnchorElement;
      expect(link).not.toBeNull();
      expect(link.getAttribute('target')).toBe('_blank');
      const rel = link.getAttribute('rel') ?? '';
      expect(rel).toContain('noopener');
      expect(rel).toContain('noreferrer');
    });

    it('sanitises malicious changelog markdown (Angular DomSanitizer)', async () => {
      const { component, fixture } = setupWithPlugin({
        changelog:
          '## 1.0.0\n\n<script>window.__pwned_cl=true</script>\n\n<img src=x onerror="window.__pwned_cl=true">',
      });
      await initAndDetect(component, fixture);
      component.selectTab('changelog');
      fixture.detectChanges();

      const el = fixture.nativeElement.querySelector('[data-testid="plugin-changelog"]');
      expect(el).not.toBeNull();
      const html = el.innerHTML.toLowerCase();
      expect(html).not.toContain('<script');
      expect(html).not.toContain('onerror');
      expect(
        (window as unknown as { __pwned_cl?: boolean }).__pwned_cl,
        'sanitiser must prevent inline-script execution'
      ).not.toBe(true);
    });

    it('draws a mermaid fence in the changelog as a diagram', async () => {
      const { component, fixture } = setupWithPlugin({
        changelog: `## 1.2.0\n\n${MERMAID_FENCE}`,
      });
      await initAndDetect(component, fixture);
      component.selectTab('changelog');
      fixture.detectChanges();

      const svg = await diagramIn(fixture, 'plugin-changelog');
      expect(svg.querySelector('text')?.textContent).toContain('A --> B');
    });

    it('shows the fallback message when the changelog tab is active without content', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      component.selectTab('changelog');
      fixture.detectChanges();

      expect(fixture.nativeElement.querySelector('[data-testid="plugin-changelog"]')).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="no-changelog-msg"]')
      ).not.toBeNull();
    });

    it('does NOT show the changelog tab or content for an unverified plugin (XSS trust boundary)', async () => {
      const { component, fixture } = setupWithPlugin({
        changelog: '## Evil\n\n<img src=x onerror=alert(1)>',
        verification_status: 'signature_invalid',
      });
      await initAndDetect(component, fixture);

      expect(fixture.nativeElement.querySelector('[data-testid="tab-changelog"]')).toBeNull();
      component.selectTab('changelog');
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="plugin-changelog"]')).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="no-changelog-msg"]')
      ).not.toBeNull();
    });

    it('resets to the dashboard tab when a reload drops the changelog', async () => {
      const { component, fixture } = setupWithPlugin({ changelog: '## 1.2.0\n- stuff' });
      await initAndDetect(component, fixture);
      component.selectTab('changelog');
      fixture.detectChanges();

      mockTauri.invokeHandler = (cmd: string) => defaultInvokeHandler(cmd);
      await component.onSaveSettings({ currency: 'USD' });
      fixture.detectChanges();

      expect(component.activeTab).toBe('dashboard');
      expect(fixture.nativeElement.querySelector('[data-testid="tab-changelog"]')).toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="dashboard-content"]')
      ).not.toBeNull();
    });
  });

  describe('plugin OAuth flow', () => {
    it('handleStartPluginOAuth invokes start_plugin_oauth and tracks request_id', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_plugin_oauth') return { request_id: 'req-1', expires_in: 3600 };
        return undefined;
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleStartPluginOAuth();
      expect(invokeSpy).toHaveBeenCalledWith(
        'start_plugin_oauth',
        expect.objectContaining({
          project: 'test-project',
          slug: component.plugin!.service_id ?? component.plugin!.slug,
        })
      );
      expect(component.oauthStatus).toBe('starting');
    });

    it('surfaces an error when start_plugin_oauth rejects', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_plugin_oauth') throw new Error('not configured yet');
        return undefined;
      };
      await component.handleStartPluginOAuth();
      expect(component.oauthStatus).toBe('error');
      expect(component.oauthStatusMessage).toContain('not configured');
    });

    it('handleCancelPluginOAuth clears flow state', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      component.oauthStatus = 'awaiting_redirect';
      component.oauthRedirectUri = 'http://127.0.0.1:5000/callback';
      await component.handleCancelPluginOAuth();
      expect(component.oauthStatus).toBeNull();
      expect(component.oauthRedirectUri).toBeNull();
    });

    it('progress event surfaces the redirect URI on awaiting_redirect', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'start_plugin_oauth'
          ? Promise.resolve({ request_id: 'rid', expires_in: 60 })
          : defaultInvokeHandler(cmd);
      await component.handleStartPluginOAuth();

      mockTauri.dispatchEvent('plugin_oauth_progress', {
        status: 'awaiting_redirect',
        message: 'http://127.0.0.1:5005/callback',
        request_id: 'rid',
      });
      await Promise.resolve();
      expect(component.oauthRedirectUri).toBe('http://127.0.0.1:5005/callback');
    });

    it('replays an awaiting_redirect event that arrived before start_plugin_oauth resolved', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_plugin_oauth') {
          mockTauri.dispatchEvent('plugin_oauth_progress', {
            status: 'awaiting_redirect',
            message: 'http://127.0.0.1:6001/callback',
            request_id: 'rid-early',
          });
          await Promise.resolve();
          return { request_id: 'rid-early', expires_in: 60 };
        }
        return defaultInvokeHandler(cmd);
      };
      await component.handleStartPluginOAuth();
      expect(component.oauthStatus).toBe('awaiting_redirect');
      expect(component.oauthRedirectUri).toBe('http://127.0.0.1:6001/callback');
    });

    it('progress success reloads the plugin and requests a restart', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'start_plugin_oauth'
          ? Promise.resolve({ request_id: 'rid', expires_in: 60 })
          : defaultInvokeHandler(cmd);
      await component.handleStartPluginOAuth();
      refreshSpy.mockClear();

      mockTauri.dispatchEvent('plugin_oauth_progress', {
        status: 'success',
        message: '',
        request_id: 'rid',
      });
      await new Promise((r) => setTimeout(r, 0));
      expect(refreshSpy).toHaveBeenCalledWith();
      expect(component.oauthRedirectUri).toBeNull();
    });

    it('progress error clears flow state', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'start_plugin_oauth'
          ? Promise.resolve({ request_id: 'rid', expires_in: 60 })
          : defaultInvokeHandler(cmd);
      await component.handleStartPluginOAuth();
      component.oauthRedirectUri = 'http://127.0.0.1:5005/callback';

      mockTauri.dispatchEvent('plugin_oauth_progress', {
        status: 'error',
        message: 'invalid_grant',
        request_id: 'rid',
      });
      await Promise.resolve();
      expect(component.oauthStatus).toBe('error');
      expect(component.oauthRedirectUri).toBeNull();
    });

    it('ignores progress events for a stale request_id', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'start_plugin_oauth'
          ? Promise.resolve({ request_id: 'rid', expires_in: 60 })
          : defaultInvokeHandler(cmd);
      await component.handleStartPluginOAuth();

      mockTauri.dispatchEvent('plugin_oauth_progress', {
        status: 'success',
        message: '',
        request_id: 'OTHER-rid',
      });
      await Promise.resolve();
      expect(component.oauthStatus).toBe('starting');
    });

    it('cleans up the plugin_oauth_progress listener on destroy', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      expect(mockTauri.listenHandlers['plugin_oauth_progress']).toBeDefined();
      component.ngOnDestroy();
      expect(mockTauri.listenHandlers['plugin_oauth_progress']).toBeUndefined();
    });
  });

  describe('danger zone / uninstall', () => {
    it('renders the danger zone on the dashboard tab', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      const dangerZone = fixture.nativeElement.querySelector('[data-testid="danger-zone"]');
      expect(dangerZone).not.toBeNull();
      const uninstallBtn = fixture.nativeElement.querySelector('[data-testid="uninstall-btn"]');
      expect(uninstallBtn).not.toBeNull();
    });

    it('clicking "uninstall" reveals the confirm prompt', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      const btn = fixture.nativeElement.querySelector(
        '[data-testid="uninstall-btn"]'
      ) as HTMLButtonElement;
      btn.click();
      fixture.detectChanges();

      expect(component.confirmingRemove).toBe(true);
      expect(
        fixture.nativeElement.querySelector('[data-testid="uninstall-confirm-prompt"]')
      ).not.toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="uninstall-confirm-btn"]')
      ).not.toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="uninstall-cancel-btn"]')
      ).not.toBeNull();
    });

    it('clicking "cancel" hides the confirm prompt without invoking remove_plugin', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);

      const uninstallBtn = fixture.nativeElement.querySelector(
        '[data-testid="uninstall-btn"]'
      ) as HTMLButtonElement;
      uninstallBtn.click();
      fixture.detectChanges();

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const cancelBtn = fixture.nativeElement.querySelector(
        '[data-testid="uninstall-cancel-btn"]'
      ) as HTMLButtonElement;
      cancelBtn.click();
      fixture.detectChanges();

      expect(component.confirmingRemove).toBe(false);
      expect(invokeSpy).not.toHaveBeenCalledWith('remove_plugin', expect.anything());
    });

    it('clicking "yes, uninstall" invokes remove_plugin with the slug', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      component.confirmingRemove = true;
      await component.onConfirmUninstall();

      expect(invokeSpy).toHaveBeenCalledWith('remove_plugin', { slug: 'example-plugin' });
    });

    it('on success, signals restart and navigates back to /plugins', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      const projectState = TestBed.inject(ProjectStateService);
      projectState['setStatus'](projectState.defaultProject() ?? '', 'ready');

      await component.onConfirmUninstall();

      expect(refreshSpy).toHaveBeenCalledWith();
      expect(mockRouter.navigate).toHaveBeenCalledWith(['/projects', 'test-project', 'plugins']);
    });

    it('on error, surfaces the message and resets state', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'remove_plugin') return Promise.reject(new Error('remove failed'));
        return defaultInvokeHandler(cmd);
      };
      component.confirmingRemove = true;

      await component.onConfirmUninstall();

      expect(component.error).toBe('remove failed');
      expect(component.removing).toBe(false);
      expect(component.confirmingRemove).toBe(false);
      expect(mockRouter.navigate).not.toHaveBeenCalledWith([
        '/projects',
        'test-project',
        'plugins',
      ]);
    });

    it('in-flight guard: a second onConfirmUninstall while removing is a no-op', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      component.removing = true;

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.onConfirmUninstall();

      expect(invokeSpy).not.toHaveBeenCalledWith('remove_plugin', expect.anything());
    });

    it('disables both buttons via [disabled] while removing is true', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);

      const pendingRemove = createDeferred();
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'remove_plugin') return pendingRemove.promise;
        return defaultInvokeHandler(cmd);
      };

      const uninstallBtn = fixture.nativeElement.querySelector(
        '[data-testid="uninstall-btn"]'
      ) as HTMLButtonElement;
      uninstallBtn.click();
      fixture.detectChanges();

      const promise = component.onConfirmUninstall();
      await new Promise((r) => setTimeout(r, 0));
      fixture.detectChanges();

      const confirmBtn = fixture.nativeElement.querySelector(
        '[data-testid="uninstall-confirm-btn"]'
      ) as HTMLButtonElement;
      const cancelBtn = fixture.nativeElement.querySelector(
        '[data-testid="uninstall-cancel-btn"]'
      ) as HTMLButtonElement;
      expect(confirmBtn.disabled).toBe(true);
      expect(cancelBtn.disabled).toBe(true);

      pendingRemove.resolve();
      await promise;
    });
  });

  describe('credentials section in Settings tab', () => {
    /** Mock plugin entry with two auth_fields (required PAT, optional OAuth token); mirrors a host-bridged plugin manifest shape. */
    const PLUGIN_WITH_AUTH = {
      plugins: [
        {
          slug: 'example-plugin',
          name: 'Example Plugin Bridge',
          service_id: 'example-plugin',
          version: '0.1.1',
          description: 'Example Plugin integration',
          enabled: false,
          configured: false,
          auth_fields: [
            {
              key: 'example_pat',
              label: 'Example Plugin Personal Access Token',
              field_type: 'password',
              placeholder: 'tok_...',
              is_secret: true,
              required: true,
            },
            {
              key: 'example_oauth',
              label: 'Example Plugin OAuth Token',
              field_type: 'password',
              placeholder: 'oauth_...',
              is_secret: true,
              required: false,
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
      ],
    };

    function setupWithAuth(slug = 'example-plugin') {
      const mockTauri = new MockTauriService();
      mockTauri.invokeHandler = (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return Promise.resolve({
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              default_project: 'test-project',
            });
          case 'get_plugins':
            return Promise.resolve(JSON.parse(JSON.stringify(PLUGIN_WITH_AUTH)));
          case 'plugin_load_settings':
            return Promise.resolve({});
          case 'get_integrations':
            return Promise.resolve(JSON.parse(JSON.stringify(MOCK_INTEGRATIONS)));
          default:
            return Promise.resolve(undefined);
        }
      };

      TestBed.configureTestingModule({
        imports: [PluginDetailComponent],
        providers: [
          { provide: TauriService, useValue: mockTauri },
          { provide: Router, useValue: mockRouter },
        ],
      });

      const projectState = TestBed.inject(ProjectStateService);
      projectState.defaultProject.set('test-project');
      refreshSpy = vi.spyOn(TestBed.inject(PendingChangesService), 'refresh').mockResolvedValue();

      const fixture = TestBed.createComponent(PluginDetailComponent);
      fixture.componentRef.setInput('project', 'test-project');
      fixture.componentRef.setInput('slug', slug);
      return { component: fixture.componentInstance, fixture, mockTauri };
    }

    it('renders the credentials section in Settings tab when auth_fields present', async () => {
      const { component, fixture } = setupWithAuth();
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();

      const section = fixture.nativeElement.querySelector('[data-testid="credentials-section"]');
      expect(section).not.toBeNull();
      const form = fixture.nativeElement.querySelector('[data-testid="plugin-credentials-form"]');
      expect(form).not.toBeNull();
    });

    it('does not render the credentials section when auth_fields is empty', async () => {
      const { component, fixture } = setup();
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();

      const section = fixture.nativeElement.querySelector('[data-testid="credentials-section"]');
      expect(section).toBeNull();
    });

    it('shows "no credentials or settings" when both auth_fields empty and schema null', async () => {
      const mockTauri = new MockTauriService();
      mockTauri.invokeHandler = (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return Promise.resolve({
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              default_project: 'test-project',
            });
          case 'get_plugins':
            return Promise.resolve(JSON.parse(JSON.stringify(MOCK_PLUGINS_NO_SP)));
          case 'plugin_load_settings':
            return Promise.resolve({});
          case 'get_integrations':
            return Promise.resolve(JSON.parse(JSON.stringify(MOCK_INTEGRATIONS)));
          default:
            return Promise.resolve(undefined);
        }
      };

      TestBed.configureTestingModule({
        imports: [PluginDetailComponent],
        providers: [
          { provide: TauriService, useValue: mockTauri },
          { provide: Router, useValue: mockRouter },
        ],
      });
      const projectState = TestBed.inject(ProjectStateService);
      projectState.defaultProject.set('test-project');
      projectState['setStatus'](projectState.defaultProject() ?? '', 'ready');

      const fixture = TestBed.createComponent(PluginDetailComponent);
      fixture.componentRef.setInput('project', 'test-project');
      fixture.componentRef.setInput('slug', 'basic-tool');
      const component = fixture.componentInstance;
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();

      const msg = fixture.nativeElement.querySelector('[data-testid="no-settings-msg"]');
      expect(msg).not.toBeNull();
    });

    it('onSaveCredentials invokes save_plugin_credentials with correct args', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.onSaveCredentials({
        credentials: { example_pat: 'tok_REAL_TOKEN' },
      });

      expect(invokeSpy).toHaveBeenCalledWith('save_plugin_credentials', {
        project: 'test-project',
        slug: 'example-plugin',
        credentials: { example_pat: 'tok_REAL_TOKEN' },
      });
      expect(component.success).toContain('1 field');
    });

    it('onSaveCredentials with 2 fields shows pluralized success message', async () => {
      const { component, fixture } = setupWithAuth();
      await initAndDetect(component, fixture);

      await component.onSaveCredentials({
        credentials: { example_pat: 'a', example_oauth: 'b' },
      });

      expect(component.success).toContain('2 fields');
    });

    it('onSaveCredentials surfaces Tauri errors in component.error', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'save_plugin_credentials') {
          return Promise.reject(new Error('signature verification failed'));
        }
        return Promise.resolve(undefined);
      };

      await component.onSaveCredentials({ credentials: { example_pat: 'x' } });

      expect(component.error).toContain('signature verification failed');
      expect(component.success).toBe('');
    });

    it('onSaveCredentials sets an error (not silent return) when plugin is null', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.onSaveCredentials({ credentials: { example_pat: 'x' } });
      expect(invokeSpy).not.toHaveBeenCalled();
      expect(component.error).toContain('Plugin not loaded');
      expect(fixture).toBeDefined();
    });

    it('save success refreshes the pending changes', async () => {
      const { component, fixture } = setupWithAuth();
      await initAndDetect(component, fixture);
      const projectState = TestBed.inject(ProjectStateService);
      projectState['setStatus'](projectState.defaultProject() ?? '', 'ready');

      await component.onSaveCredentials({ credentials: { example_pat: 'tok_X' } });

      expect(refreshSpy).toHaveBeenCalledWith();
    });

    it('save refreshes the plugin entry so the configured badge can flip', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      expect(component.plugin?.configured).toBe(false);

      const configuredVariant = JSON.parse(JSON.stringify(PLUGIN_WITH_AUTH));
      configuredVariant.plugins[0].configured = true;
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'save_plugin_credentials') return Promise.resolve(undefined);
        if (cmd === 'get_plugins') return Promise.resolve(configuredVariant);
        return Promise.resolve(undefined);
      };

      await component.onSaveCredentials({ credentials: { example_pat: 'tok_X' } });

      expect(component.plugin?.configured).toBe(true);
    });

    it('save success message survives a post-save refresh failure', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'save_plugin_credentials') return Promise.resolve(undefined);
        if (cmd === 'get_plugins') return Promise.reject(new Error('reload failed'));
        return Promise.resolve(undefined);
      };

      await component.onSaveCredentials({ credentials: { example_pat: 'tok_X' } });

      expect(component.success).toContain('Credentials saved');
      expect(component.error).toBe('');
    });

    it('clear event from the form opens the confirm prompt instead of deleting', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const resetBtn = fixture.nativeElement.querySelector(
        '[data-testid="reset-credentials-btn"]'
      ) as HTMLButtonElement;
      resetBtn.click();
      fixture.detectChanges();

      expect(component.confirmingReset).toBe(true);
      expect(
        fixture.nativeElement.querySelector('[data-testid="reset-confirm-prompt"]')
      ).not.toBeNull();
      const deleteCall = invokeSpy.mock.calls.find((c) => c[0] === 'delete_plugin_credentials');
      expect(deleteCall).toBeUndefined();
    });

    it('confirm button invokes delete_plugin_credentials', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.onResetCredentials();

      expect(invokeSpy).toHaveBeenCalledWith('delete_plugin_credentials', {
        project: 'test-project',
        slug: 'example-plugin',
      });
      expect(component.success).toContain('cleared');
    });

    it('reset clears confirmingReset + resetting flags after success', async () => {
      const { component, fixture } = setupWithAuth();
      await initAndDetect(component, fixture);
      component.confirmingReset = true;

      await component.onResetCredentials();

      expect(component.confirmingReset).toBe(false);
      expect(component.resetting).toBe(false);
    });

    it('reset success refreshes the pending changes', async () => {
      const { component, fixture } = setupWithAuth();
      await initAndDetect(component, fixture);
      const projectState = TestBed.inject(ProjectStateService);
      projectState['setStatus'](projectState.defaultProject() ?? '', 'ready');

      await component.onResetCredentials();

      expect(refreshSpy).toHaveBeenCalledWith();
    });

    it('onResetCredentials sets an error (not silent return) when plugin is null', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.onResetCredentials();
      expect(invokeSpy).not.toHaveBeenCalled();
      expect(component.error).toContain('Plugin not loaded');
      expect(fixture).toBeDefined();
    });

    it('onResetCredentials surfaces Tauri errors in component.error', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'delete_plugin_credentials') {
          return Promise.reject(new Error('IO error: permission denied'));
        }
        return Promise.resolve(undefined);
      };

      await component.onResetCredentials();

      expect(component.error).toContain('permission denied');
    });

    it('onClearField invokes delete_plugin_credential_field with the key', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      await initAndDetect(component, fixture);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.onClearField('example_pat');

      expect(invokeSpy).toHaveBeenCalledWith('delete_plugin_credential_field', {
        project: 'test-project',
        slug: 'example-plugin',
        key: 'example_pat',
      });
      expect(component.success).toContain('example_pat');
    });

    it('onClearField sets an error (not silent return) when plugin is null', async () => {
      const { component, fixture, mockTauri } = setupWithAuth();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.onClearField('example_pat');
      expect(invokeSpy).not.toHaveBeenCalled();
      expect(component.error).toContain('Plugin not loaded');
      expect(fixture).toBeDefined();
    });

    it('passes configured_fields to the credentials form so the "set" badge renders', async () => {
      const withConfigured = JSON.parse(JSON.stringify(PLUGIN_WITH_AUTH));
      withConfigured.plugins[0].configured_fields = ['example_pat'];
      const mockTauri = new MockTauriService();
      mockTauri.invokeHandler = (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return Promise.resolve({
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              default_project: 'test-project',
            });
          case 'get_plugins':
            return Promise.resolve(withConfigured);
          case 'plugin_load_settings':
            return Promise.resolve({});
          case 'get_integrations':
            return Promise.resolve(JSON.parse(JSON.stringify(MOCK_INTEGRATIONS)));
          default:
            return Promise.resolve(undefined);
        }
      };
      TestBed.configureTestingModule({
        imports: [PluginDetailComponent],
        providers: [
          { provide: TauriService, useValue: mockTauri },
          { provide: Router, useValue: mockRouter },
        ],
      });
      const projectState = TestBed.inject(ProjectStateService);
      projectState.defaultProject.set('test-project');
      const fixture = TestBed.createComponent(PluginDetailComponent);
      fixture.componentRef.setInput('project', 'test-project');
      fixture.componentRef.setInput('slug', 'example-plugin');
      const component = fixture.componentInstance;
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();

      const badges = fixture.nativeElement.querySelectorAll(
        '[data-testid="cred-configured-badge"]'
      );
      expect(badges.length).toBe(1);
    });

    it('passes current_values to the credentials form so a non-secret field is prefilled', async () => {
      const withValue = JSON.parse(JSON.stringify(PLUGIN_WITH_AUTH));
      withValue.plugins[0].auth_fields.push({
        key: 'base_url',
        label: 'Base URL',
        field_type: 'text',
        placeholder: 'https://api.example.com',
        is_secret: false,
        required: true,
      });
      withValue.plugins[0].configured_fields = ['base_url'];
      withValue.plugins[0].current_values = { base_url: 'https://tenant.example.com' };
      const mockTauri = new MockTauriService();
      mockTauri.invokeHandler = (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return Promise.resolve({
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              default_project: 'test-project',
            });
          case 'get_plugins':
            return Promise.resolve(withValue);
          case 'plugin_load_settings':
            return Promise.resolve({});
          case 'get_integrations':
            return Promise.resolve(JSON.parse(JSON.stringify(MOCK_INTEGRATIONS)));
          default:
            return Promise.resolve(undefined);
        }
      };
      TestBed.configureTestingModule({
        imports: [PluginDetailComponent],
        providers: [
          { provide: TauriService, useValue: mockTauri },
          { provide: Router, useValue: mockRouter },
        ],
      });
      const projectState = TestBed.inject(ProjectStateService);
      projectState.defaultProject.set('test-project');
      const fixture = TestBed.createComponent(PluginDetailComponent);
      fixture.componentRef.setInput('project', 'test-project');
      fixture.componentRef.setInput('slug', 'example-plugin');
      const component = fixture.componentInstance;
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();

      const input = fixture.nativeElement.querySelector(
        '[data-testid="cred-input-base_url"]'
      ) as HTMLInputElement;
      expect(input.value).toBe('https://tenant.example.com');
    });

    it('hides the credentials section when the plugin is not verified', async () => {
      const unverified = JSON.parse(JSON.stringify(PLUGIN_WITH_AUTH));
      unverified.plugins[0].verification_status = 'invalid_signature';
      const mockTauri = new MockTauriService();
      mockTauri.invokeHandler = (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return Promise.resolve({
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              default_project: 'test-project',
            });
          case 'get_plugins':
            return Promise.resolve(unverified);
          case 'plugin_load_settings':
            return Promise.resolve({});
          case 'get_integrations':
            return Promise.resolve(JSON.parse(JSON.stringify(MOCK_INTEGRATIONS)));
          default:
            return Promise.resolve(undefined);
        }
      };

      TestBed.configureTestingModule({
        imports: [PluginDetailComponent],
        providers: [
          { provide: TauriService, useValue: mockTauri },
          { provide: Router, useValue: mockRouter },
        ],
      });
      const projectState = TestBed.inject(ProjectStateService);
      projectState.defaultProject.set('test-project');
      projectState['setStatus'](projectState.defaultProject() ?? '', 'ready');

      const fixture = TestBed.createComponent(PluginDetailComponent);
      fixture.componentRef.setInput('project', 'test-project');
      fixture.componentRef.setInput('slug', 'example-plugin');
      const component = fixture.componentInstance;
      await initAndDetect(component, fixture);
      component.selectTab('settings');
      fixture.detectChanges();

      expect(fixture.nativeElement.querySelector('[data-testid="credentials-section"]')).toBeNull();
    });
  });
});
