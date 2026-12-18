import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { IntegrationsComponent } from './integrations.component';
import { TauriService } from '../services/tauri.service';
import { ProjectStateService } from '../services/project-state.service';
import { LoggerService } from '../services/logger.service';
import { FeatureFlagsService } from '../services/feature-flags.service';
import { FakeFeatureFlagsService } from '../testing/fake-feature-flags.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { createDeferred } from '../testing/deferred';
import type { IntegrationStatusEntry } from '../models/integration';
import { makeMockLogger } from '../testing/mock-logger';

/** Mock LoggerService for unit tests (no Tauri context). */
const MOCK_INTEGRATIONS = {
  services: [
    {
      service: 'gitlab',
      enabled: true,
      configured: true,
      display_name: 'GitLab',
      description: 'Code hosting',
      auth_fields: [
        {
          key: 'token',
          label: 'Token',
          field_type: 'password',
          placeholder: 'glpat-...',
          oauth_flow: false,
        },
      ],
      current_values: {},
      mappings: undefined,
    },
    {
      service: 'redmine',
      enabled: false,
      configured: false,
      display_name: 'Redmine',
      description: 'Project management',
      auth_fields: [
        {
          key: 'url',
          label: 'URL',
          field_type: 'url',
          placeholder: 'https://...',
          oauth_flow: false,
        },
        {
          key: 'api_key',
          label: 'API Key',
          field_type: 'password',
          placeholder: '',
          oauth_flow: false,
        },
      ],
      current_values: {},
      mappings: { tracker: 1 },
    },
    {
      service: 'github',
      enabled: false,
      configured: false,
      display_name: 'GitHub',
      description: 'Code hosting and CI/CD platform',
      auth_fields: [
        {
          key: 'token',
          label: 'GitHub Access Token',
          field_type: 'password',
          placeholder: 'gho_...',
          oauth_flow: true,
        },
      ],
      current_values: {},
      mappings: undefined,
    },
    {
      service: 'sharepoint',
      enabled: false,
      configured: false,
      display_name: 'SharePoint',
      description: 'Microsoft 365',
      auth_fields: [
        {
          key: 'access_token',
          label: 'Access Token',
          field_type: 'password',
          placeholder: '',
          oauth_flow: true,
        },
        {
          key: 'refresh_token',
          label: 'Refresh Token',
          field_type: 'password',
          placeholder: '',
          oauth_flow: true,
        },
        {
          key: 'client_id',
          label: 'Client ID',
          field_type: 'text',
          placeholder: '',
          oauth_flow: false,
        },
        {
          key: 'tenant_id',
          label: 'Tenant ID',
          field_type: 'text',
          placeholder: '',
          oauth_flow: false,
        },
        {
          key: 'site_id',
          label: 'Site ID',
          field_type: 'text',
          placeholder: '',
          oauth_flow: false,
        },
      ],
      current_values: {},
      mappings: undefined,
    },
  ],
  os: [
    {
      service: 'reminders',
      enabled: true,
      display_name: 'Reminders',
      description: 'Native reminders',
    },
  ],
};

function cloneMockIntegrations(): typeof MOCK_INTEGRATIONS {
  return JSON.parse(JSON.stringify(MOCK_INTEGRATIONS));
}

function setupMockTauri(mockTauri: MockTauriService): void {
  mockTauri.invokeHandler = async (cmd: string) => {
    switch (cmd) {
      case 'list_projects':
        return {
          projects: [{ name: 'test-project', dir: '/tmp/test' }],
          active_project: 'test-project',
        };
      case 'get_integrations':
        return cloneMockIntegrations();
      case 'list_available_ides':
        return [];
      case 'get_selected_ide':
        return null;
      case 'validate_os_integrations_on_startup':
        return [];
      default:
        return undefined;
    }
  };
}

describe('IntegrationsComponent', () => {
  let component: IntegrationsComponent;
  let fixture: ComponentFixture<IntegrationsComponent>;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;
  let mockLogger: ReturnType<typeof makeMockLogger>;
  let flags: FakeFeatureFlagsService;

  beforeEach(async () => {
    flags = new FakeFeatureFlagsService();
    mockTauri = new MockTauriService();
    setupMockTauri(mockTauri);
    mockLogger = makeMockLogger();

    (
      IntegrationsComponent as unknown as { validationByProject: Map<string, Promise<void>> }
    ).validationByProject.clear();

    await TestBed.configureTestingModule({
      imports: [IntegrationsComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
        { provide: FeatureFlagsService, useValue: flags },
        provideRouter([]),
      ],
    }).compileComponents();

    projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set('test-project');
    projectState.status.set('ready');

    fixture = TestBed.createComponent(IntegrationsComponent);
    component = fixture.componentInstance;
  });

  afterEach(() => {
    component.ngOnDestroy();
  });

  it('should create', () => {
    expect(component).toBeTruthy();
  });

  it('should load active project and integrations on init', async () => {
    await component.ngOnInit();
    expect(component.activeProject).toBe('test-project');
    expect(component.services).toHaveLength(4);
    expect(component.osIntegrations).toHaveLength(1);
  });

  function setupWithSlack(): void {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'list_projects':
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            active_project: 'test-project',
          };
        case 'get_integrations':
          return {
            services: [
              ...cloneMockIntegrations().services,
              {
                service: 'slack',
                enabled: false,
                configured: false,
                display_name: 'Slack',
                description: 'Team messaging',
                auth_fields: [
                  {
                    key: 'access_token',
                    label: 'Slack Access Token',
                    field_type: 'password',
                    placeholder: 'xoxe.xoxp-...',
                    oauth_flow: true,
                  },
                  {
                    key: 'refresh_token',
                    label: 'Refresh Token',
                    field_type: 'password',
                    placeholder: 'xoxe-1-...',
                    oauth_flow: true,
                  },
                ],
                current_values: {},
                mappings: undefined,
                oauth_provider_label: 'Slack',
              },
            ],
            os: [],
          };
        case 'list_available_ides':
          return [];
        case 'get_selected_ide':
          return null;
        default:
          return undefined;
      }
    };
  }

  it('shows slack and sharepoint with every flag off', async () => {
    setupWithSlack();
    await component.ngOnInit();
    const serviceNames = component.services.map((s) => s.service);
    expect(serviceNames).toContain('slack');
    expect(serviceNames).toContain('sharepoint');
  });

  describe('Office flag (ADR-058)', () => {
    const flaggedServices = ['office'] as const;
    const unflaggedServices = ['github', 'atlassian'] as const;

    function setupWithFlaggedServices(): void {
      const extra = [...flaggedServices, ...unflaggedServices].map((svc) => ({
        service: svc,
        enabled: false,
        configured: false,
        display_name: svc,
        description: '',
        auth_fields: [],
        current_values: {},
        mappings: undefined,
      }));
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              active_project: 'test-project',
            };
          case 'get_integrations':
            return {
              services: [...cloneMockIntegrations().services, ...extra],
              os: [],
            };
          case 'list_available_ides':
            return [];
          case 'get_selected_ide':
            return null;
          case 'validate_os_integrations_on_startup':
            return [];
          default:
            return undefined;
        }
      };
    }

    it.each(flaggedServices)('hides %s row while the office flag is off (default)', async (svc) => {
      setupWithFlaggedServices();
      flags.setFlag('office', false);
      await component.ngOnInit();
      expect(component.services.map((s) => s.service)).not.toContain(svc);
    });

    it.each(flaggedServices)('shows %s row while the office flag is on', async (svc) => {
      setupWithFlaggedServices();
      flags.setFlag('office', true);
      await component.ngOnInit();
      expect(component.services.map((s) => s.service)).toContain(svc);
    });

    it.each(unflaggedServices)('shows %s row while the office flag is off', async (svc) => {
      setupWithFlaggedServices();
      flags.setFlag('office', false);
      await component.ngOnInit();
      expect(component.services.map((s) => s.service)).toContain(svc);
    });

    it('hides the Office row again when the office flag turns off mid-session', async () => {
      setupWithFlaggedServices();
      flags.setFlag('office', true);
      await component.ngOnInit();
      fixture.detectChanges();
      expect(component.services.map((s) => s.service)).toContain('office');

      flags.setFlag('office', false);
      await new Promise((resolve) => setTimeout(resolve, 0));
      fixture.detectChanges();

      expect(component.services.map((s) => s.service)).not.toContain('office');
    });

    it('reveals the Office row when the office flag turns on mid-session', async () => {
      setupWithFlaggedServices();
      flags.setFlag('office', false);
      await component.ngOnInit();
      fixture.detectChanges();
      const namesOff = component.services.map((s) => s.service);
      for (const svc of flaggedServices) {
        expect(namesOff).not.toContain(svc);
      }

      flags.setFlag('office', true);
      await new Promise((resolve) => setTimeout(resolve, 0));
      fixture.detectChanges();

      const namesOn = component.services.map((s) => s.service);
      for (const svc of flaggedServices) {
        expect(namesOn).toContain(svc);
      }
    });
  });

  it('shows the browser block only while the browser flag is on', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects') return { projects: [], active_project: 'test' };
      if (cmd === 'get_integrations') return { services: [], os: [] };
      return undefined;
    };
    await component.ngOnInit();
    fixture.detectChanges();
    const slot = () =>
      (fixture.nativeElement as HTMLElement).querySelector(
        '[data-testid="integrations-browser-slot"]'
      );
    expect(slot()).toBeNull();
    flags.setFlag('browser', true);
    fixture.detectChanges();
    expect(slot()?.querySelector('app-browser-integration')).not.toBeNull();
    flags.setFlag('browser', false);
    fixture.detectChanges();
    expect(slot()).toBeNull();
  });

  it('builds the browser block anew for another project', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects') return { projects: [], active_project: 'test' };
      if (cmd === 'get_integrations') return { services: [], os: [] };
      return undefined;
    };
    await component.ngOnInit();
    flags.setFlag('browser', true);
    fixture.detectChanges();
    const block = () =>
      (fixture.nativeElement as HTMLElement).querySelector('app-browser-integration');
    const before = block();
    expect(before).not.toBeNull();
    TestBed.inject(ProjectStateService).activeProject.set('other-project');
    component.loadActiveProject();
    fixture.detectChanges();
    expect(block()).not.toBeNull();
    expect(block()).not.toBe(before);
  });

  it('should set error when loadIntegrations fails', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects') return { projects: [], active_project: 'test' };
      if (cmd === 'get_integrations') throw new Error('network error');
      return undefined;
    };
    await component.ngOnInit();
    expect(component.error).toBe('network error');
  });

  it('should not load integrations without active project', async () => {
    const projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set(null);
    const invokeSpy = vi.spyOn(mockTauri, 'invoke');
    await component.ngOnInit();
    expect(invokeSpy).not.toHaveBeenCalledWith('get_integrations', expect.anything());
  });

  describe('toggleExpand()', () => {
    it('expands a service', () => {
      component.toggleExpand('gitlab');
      expect(component.expandedService).toBe('gitlab');
    });

    it('collapses an already expanded service', () => {
      component.expandedService = 'gitlab';
      component.toggleExpand('gitlab');
      expect(component.expandedService).toBeNull();
    });

    it('switches to a different service', () => {
      component.expandedService = 'gitlab';
      component.toggleExpand('redmine');
      expect(component.expandedService).toBe('redmine');
    });
  });

  describe('toggleService()', () => {
    it('sets enabled and marks needsRestart', async () => {
      await component.ngOnInit();
      const event = { target: { checked: false } } as unknown as Event;
      await component.toggleService(component.services[0], event);
      expect(component.services[0].enabled).toBe(false);
      expect(projectState.needsRestart).toBe(true);
    });

    it('invokes set_integration_enabled', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const event = { target: { checked: true } } as unknown as Event;
      await component.toggleService(component.services[0], event);
      expect(invokeSpy).toHaveBeenCalledWith('set_integration_enabled', {
        project: 'test-project',
        service: 'gitlab',
        enabled: true,
      });
    });

    it('reverts checkbox on error', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_integration_enabled') throw new Error('failed');
        return undefined;
      };
      const target = { checked: true };
      const event = { target } as unknown as Event;
      await component.toggleService(component.services[0], event);
      expect(target.checked).toBe(false);
      expect(component.error).toBe('failed');
    });
  });

  describe('toggleOsService()', () => {
    it('sets enabled and marks needsRestart', async () => {
      await component.ngOnInit();
      const event = { target: { checked: false } } as unknown as Event;
      await component.toggleOsService(component.osIntegrations[0], event);
      expect(component.osIntegrations[0].enabled).toBe(false);
      expect(projectState.needsRestart).toBe(true);
    });

    it('reverts checkbox on error', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_os_integration_enabled') throw new Error('denied');
        return undefined;
      };
      const target = { checked: false };
      const event = { target } as unknown as Event;
      await component.toggleOsService(component.osIntegrations[0], event);
      expect(target.checked).toBe(true);
      expect(component.error).toBe('denied');
    });

    it('error div has whitespace-pre-line class for multiline display', async () => {
      await component.ngOnInit();
      const permissionError =
        'Reminders access denied: Access was denied\nGrant access in System Settings > Privacy & Security > Reminders';
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_os_integration_enabled') throw new Error(permissionError);
        return undefined;
      };
      const target = { checked: true };
      const event = { target } as unknown as Event;
      await component.toggleOsService(component.osIntegrations[0], event);

      expect(component.error).toBe(permissionError);
      expect(target.checked).toBe(false);

      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();

      const errorDiv = fixture.nativeElement.querySelector('[data-testid="integrations-error"]');
      expect(errorDiv).not.toBeNull();
      expect(errorDiv.classList.contains('whitespace-pre-line')).toBe(true);
      expect(errorDiv.textContent).toContain('System Settings');
    });
  });

  describe('onOsToggleClick()', () => {
    it('displays_multi_line_error_with_preserved_newlines', async () => {
      await component.ngOnInit();
      const multiLineError =
        'Calendar access is turned off for Speedwave. To turn it on, allow Speedwave in System Settings > Privacy & Security > Calendars, or run in Terminal:\ntccutil reset Calendar pl.speedwave.desktop\nThen click the toggle again.';
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_os_integration_enabled') throw new Error(multiLineError);
        return undefined;
      };
      const os = component.osIntegrations[0];
      const event = { stopPropagation: vi.fn() } as unknown as Event;
      await component.onOsToggleClick(os, event);

      expect(component.error).toBe(multiLineError);

      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();

      const errorDiv = fixture.nativeElement.querySelector('[data-testid="integrations-error"]');
      expect(errorDiv).not.toBeNull();
      expect(errorDiv.classList.contains('whitespace-pre-line')).toBe(true);
    });

    it('displays_silent_reject_recovery_text', async () => {
      await component.ngOnInit();
      const silentRejectError =
        "macOS did not give Speedwave access to Calendar. If you clicked Don't Allow, allow Speedwave in System Settings > Privacy & Security > Calendars, or run in Terminal:\ntccutil reset Calendar pl.speedwave.desktop\nThen click the toggle again. If no macOS dialog appeared, report it as a Speedwave bug.";
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_os_integration_enabled') throw new Error(silentRejectError);
        return undefined;
      };
      const os = component.osIntegrations[0];
      const event = { stopPropagation: vi.fn() } as unknown as Event;
      await component.onOsToggleClick(os, event);

      expect(component.error).toContain("If you clicked Don't Allow");
    });

    it('reverts_toggle_state_on_permission_failure', async () => {
      await component.ngOnInit();
      const os = component.osIntegrations[0];
      const previous = os.enabled;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_os_integration_enabled') throw new Error('Permission denied');
        return undefined;
      };
      const event = { stopPropagation: vi.fn() } as unknown as Event;
      await component.onOsToggleClick(os, event);

      expect(os.enabled).toBe(previous);
    });
  });

  describe('handleSaveCredentials()', () => {
    it('invokes save_integration_credentials and reloads', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleSaveCredentials({
        svc: component.services[0],
        credentials: { token: 'glpat-test' },
        mappings: null,
      });
      expect(invokeSpy).toHaveBeenCalledWith('save_integration_credentials', {
        project: 'test-project',
        service: 'gitlab',
        credentials: { token: 'glpat-test' },
      });
      expect(projectState.needsRestart).toBe(true);
    });

    it('saves redmine mappings alongside credentials', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleSaveCredentials({
        svc: component.services[1],
        credentials: { url: 'https://redmine.test' },
        mappings: { tracker: 2, status: 5 },
      });
      expect(invokeSpy).toHaveBeenCalledWith('save_redmine_mappings', {
        project: 'test-project',
        mappings: { tracker: 2, status: 5 },
      });
    });

    it('sets error on failure', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'save_integration_credentials') throw new Error('save failed');
        return undefined;
      };
      await component.handleSaveCredentials({
        svc: component.services[0],
        credentials: { token: 'glpat-test' },
        mappings: null,
      });
      expect(component.error).toBe('save failed');
    });

    it('auto-enables service after save', async () => {
      await component.ngOnInit();

      const afterSaveIntegrations = cloneMockIntegrations();
      afterSaveIntegrations.services = afterSaveIntegrations.services.map((s) =>
        s.service === 'redmine' ? { ...s, configured: true, enabled: false } : s
      );
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              active_project: 'test-project',
            };
          case 'get_integrations':
            return afterSaveIntegrations;
          default:
            return undefined;
        }
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleSaveCredentials({
        svc: component.services[1],
        credentials: { api_key: 'secret123' },
        mappings: null,
      });
      expect(invokeSpy).toHaveBeenCalledWith('set_integration_enabled', {
        project: 'test-project',
        service: 'redmine',
        enabled: true,
      });
    });
  });

  describe('handleSaveCredentials() ordering', () => {
    it('calls autoEnableIfConfigured before requestRestart', async () => {
      await component.ngOnInit();
      const callLog: string[] = [];

      const afterSave = cloneMockIntegrations();
      afterSave.services = afterSave.services.map((s) =>
        s.service === 'redmine' ? { ...s, configured: true, enabled: false } : s
      );
      mockTauri.invokeHandler = async (cmd: string) => {
        callLog.push(cmd);
        if (cmd === 'get_integrations') return afterSave;
        return undefined;
      };

      const originalRequestRestart = projectState.requestRestart.bind(projectState);
      vi.spyOn(projectState, 'requestRestart').mockImplementation(() => {
        callLog.push('requestRestart');
        originalRequestRestart();
      });

      await component.handleSaveCredentials({
        svc: component.services[1],
        credentials: { api_key: 'key' },
        mappings: null,
      });

      const enableIdx = callLog.indexOf('set_integration_enabled');
      const restartIdx = callLog.indexOf('requestRestart');
      expect(enableIdx).toBeGreaterThanOrEqual(0);
      expect(restartIdx).toBeGreaterThanOrEqual(0);
      expect(enableIdx).toBeLessThan(restartIdx);
    });

    it('does not call requestRestart when save_integration_credentials fails', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'save_integration_credentials') throw new Error('save failed');
        return undefined;
      };
      const restartSpy = vi.spyOn(projectState, 'requestRestart');
      await component.handleSaveCredentials({
        svc: component.services[0],
        credentials: { token: 'tok' },
        mappings: null,
      });
      expect(restartSpy).not.toHaveBeenCalled();
    });
  });

  describe('deleteCredentials()', () => {
    it('invokes delete_integration_credentials and marks needsRestart', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.deleteCredentials(component.services[0]);
      expect(invokeSpy).toHaveBeenCalledWith('delete_integration_credentials', {
        project: 'test-project',
        service: 'gitlab',
      });
      expect(projectState.needsRestart).toBe(true);
    });

    it('sets error on failure', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'delete_integration_credentials') throw new Error('delete failed');
        return undefined;
      };
      await component.deleteCredentials(component.services[0]);
      expect(component.error).toBe('delete failed');
    });

    it('auto-disables the service', async () => {
      await component.ngOnInit();
      component.services[0].enabled = true;
      component.services[0].configured = true;
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.deleteCredentials(component.services[0]);
      expect(invokeSpy).toHaveBeenCalledWith('set_integration_enabled', {
        project: 'test-project',
        service: 'gitlab',
        enabled: false,
      });
    });
  });

  describe('toggleService for unconfigured service', () => {
    it('invokes set_integration_enabled (backend validates configuration)', async () => {
      await component.ngOnInit();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_integration_enabled') throw new Error('Service not configured');
        return undefined;
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockClear();
      const target = { checked: true };
      const event = { target } as unknown as Event;
      await component.toggleService(component.services[1], event);
      expect(invokeSpy).toHaveBeenCalledWith('set_integration_enabled', expect.anything());
      expect(target.checked).toBe(false);
      expect(component.error).toBe('Service not configured');
    });
  });

  describe('OS section visibility', () => {
    it('should hide OS section when backend returns empty os array', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              active_project: 'test-project',
            };
          case 'get_integrations':
            return { ...cloneMockIntegrations(), os: [] };
          case 'list_available_ides':
            return [];
          case 'get_selected_ide':
            return null;
          default:
            return undefined;
        }
      };
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const osSection = fixture.nativeElement.querySelector('[data-testid="integrations-os"]');
      expect(osSection).toBeNull();
      expect(component.osIntegrations).toHaveLength(0);
    });

    it('should show OS section when backend returns os entries', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const osSection = fixture.nativeElement.querySelector('[data-testid="integrations-os"]');
      expect(osSection).not.toBeNull();
      expect(component.osIntegrations.length).toBeGreaterThan(0);
    });
  });

  describe('Access control', () => {
    const accessCalls: Record<string, unknown>[] = [];

    function respondWithAccess(): void {
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'get_integration_access') {
          accessCalls.push(args ?? {});
          return { mode: 'read_only', global_read_only: false, global_locked: false };
        }
        return base(cmd, args);
      };
    }

    beforeEach(() => {
      accessCalls.length = 0;
      respondWithAccess();
    });

    async function render(): Promise<void> {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();
      await new Promise((resolve) => setTimeout(resolve, 0));
      fixture.detectChanges();
    }

    it('shows the Access control in the panel of the expanded integration', async () => {
      component.expandedService = 'gitlab';
      await render();

      const panel = fixture.nativeElement.querySelector(
        '[data-testid="integrations-expanded-gitlab"] [data-testid="integration-access"]'
      );
      expect(panel).not.toBeNull();
      expect(accessCalls).toContainEqual({ project: 'test-project', service: 'gitlab' });
      expect(
        fixture.nativeElement.querySelector('[data-testid="integration-access-always"]').checked
      ).toBe(true);
    });

    it('shows no Access control while no integration is expanded', async () => {
      await render();

      const expanded = fixture.nativeElement.querySelector(
        '[data-testid^="integrations-expanded-"]'
      );
      expect(expanded).toBeNull();
    });

    it('opens the Access switch under an enabled OS integration', async () => {
      await render();

      const row = fixture.nativeElement.querySelector(
        '[data-testid="integrations-os-row-reminders"]'
      );
      expect(row.querySelector('[data-testid="integration-access"]')).not.toBeNull();
      expect(accessCalls).toContainEqual({ project: 'test-project', service: 'reminders' });
    });

    it('shows no Access switch under a disabled OS integration', async () => {
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd !== 'get_integrations') return base(cmd, args);
        const integrations = cloneMockIntegrations();
        integrations.os = integrations.os.map((o) => ({ ...o, enabled: false }));
        return integrations;
      };
      await render();

      const row = fixture.nativeElement.querySelector(
        '[data-testid="integrations-os-row-reminders"]'
      );
      expect(row.querySelector('[data-testid="integration-access"]')).toBeNull();
      expect(row.querySelector('[data-testid="integrations-os-toggle-reminders"]')).not.toBeNull();
      expect(accessCalls).not.toContainEqual({ project: 'test-project', service: 'reminders' });
    });
  });

  describe('project_switch_succeeded event', () => {
    it('reloads active project and integrations on project_switch_succeeded', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await component.ngOnInit();
      expect(component.activeProject).toBe('test-project');

      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [
                { name: 'test-project', dir: '/tmp/test' },
                { name: 'other-project', dir: '/tmp/other' },
              ],
              active_project: 'other-project',
            };
          case 'get_integrations':
            return { services: [], os: [] };
          case 'list_available_ides':
            return [];
          case 'get_selected_ide':
            return null;
          default:
            return undefined;
        }
      };

      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other-project' });
      await fixture.whenStable();
      expect(component.activeProject).toBe('other-project');
      expect(component.services).toHaveLength(0);
    });

    it('cleans up project ready listener on destroy', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await component.ngOnInit();

      expect(
        (component as unknown as { unsubProjectSettled: unknown })['unsubProjectSettled']
      ).not.toBeNull();

      component.ngOnDestroy();

      expect(
        (component as unknown as { unsubProjectSettled: unknown })['unsubProjectSettled']
      ).toBeNull();
    });

    it('cancels active OAuth flow on project_switch_succeeded', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await component.ngOnInit();
      component.activeOAuthRequestId = 'test-rid';
      component.oauthStatus = 'polling';
      component.deviceCodeInfo = {
        user_code: 'CODE',
        verification_uri: 'https://example.com',
        expires_in: 900,
        request_id: 'test-rid',
      };

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other-project' });
      await fixture.whenStable();

      expect(invokeSpy).toHaveBeenCalledWith('cancel_sharepoint_oauth');
      expect(component.activeOAuthRequestId).toBeNull();
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.oauthStatus).toBeNull();
    });

    it('cancels starting OAuth flow on project_switch_succeeded', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      await projectState.init();
      await component.ngOnInit();
      component.oauthStatus = 'starting';

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      mockTauri.dispatchEvent('project_switch_succeeded', { project: 'other-project' });
      await fixture.whenStable();

      expect(invokeSpy).toHaveBeenCalledWith('cancel_sharepoint_oauth');
      expect(component.oauthStatus).toBeNull();
    });
  });

  it('renders app-ide-bridge sub-component', async () => {
    await component.ngOnInit();
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();
    const ideBridge = fixture.nativeElement.querySelector('app-ide-bridge');
    expect(ideBridge).not.toBeNull();
  });

  describe('terminal-minimal restyle', () => {
    it('renders the header with the view-title page heading', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const title = fixture.nativeElement.querySelector('[data-testid="integrations-title"]');
      expect(title).not.toBeNull();
      expect(title.textContent).toContain('Service integrations');
      expect(title.classList.contains('view-title')).toBe(true);
    });

    it('header right slot only surfaces the project pill (count was removed)', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const count = fixture.nativeElement.querySelector('[data-testid="integrations-count"]');
      expect(count).toBeNull();

      const pill = fixture.nativeElement.querySelector('app-project-pill');
      expect(pill).not.toBeNull();
    });

    it('renders the integrations table with a header row and one row per service', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const wrapper = fixture.nativeElement.querySelector(
        '[data-testid="integrations-table-wrapper"]'
      );
      expect(wrapper).not.toBeNull();
      const rows = wrapper.querySelectorAll('tbody tr');
      expect(rows.length).toBe(component.services.length);
    });

    it('row exposes a service name, status pill, mount cell, and toggle', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const row = fixture.nativeElement.querySelector('[data-testid="integrations-row-gitlab"]');
      expect(row).not.toBeNull();
      const status = row.querySelector('[data-testid="integrations-row-status"]');
      expect(status).not.toBeNull();
      const toggle = row.querySelector('[data-testid="integrations-row-toggle-gitlab"]');
      expect(toggle).not.toBeNull();
    });

    it('clicking a row toggle flips the enabled state without expanding', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const before = component.services[0].enabled;
      const svc = component.services[0];
      await component.onRowToggle(svc, new MouseEvent('click'));
      expect(svc.enabled).toBe(!before);
      expect(component.expandedService).toBeNull();
    });

    it('expanding a row reveals the inline configuration block', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      component.toggleExpand('gitlab');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const expanded = fixture.nativeElement.querySelector(
        '[data-testid="integrations-expanded-gitlab"]'
      );
      expect(expanded).not.toBeNull();
    });

    it('mounts the IDE bridge child component below the table', async () => {
      await component.ngOnInit();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const slot = fixture.nativeElement.querySelector(
        '[data-testid="integrations-ide-bridge-slot"]'
      );
      expect(slot).not.toBeNull();
      expect(slot.querySelector('app-ide-bridge')).not.toBeNull();
    });
  });

  describe('handleStartOAuth()', () => {
    it('saves non-oauth credentials first, then starts OAuth', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_sharepoint_oauth') {
          return {
            user_code: 'CODE',
            verification_uri: 'https://example.com',
            expires_in: 900,
            request_id: 'rid-123',
          };
        }
        if (cmd === 'list_projects') {
          return { projects: [], active_project: 'test-project' };
        }
        if (cmd === 'get_integrations') {
          return cloneMockIntegrations();
        }
        return undefined;
      };

      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: {
          client_id: '550e8400-e29b-41d4-a716-446655440000',
          tenant_id: 'common',
          site_id: 'my-site',
        },
      });

      expect(invokeSpy).toHaveBeenCalledWith('save_integration_credentials', {
        project: 'test-project',
        service: 'sharepoint',
        credentials: {
          client_id: '550e8400-e29b-41d4-a716-446655440000',
          tenant_id: 'common',
          site_id: 'my-site',
        },
      });
      expect(invokeSpy).toHaveBeenCalledWith('start_sharepoint_oauth', {
        project: 'test-project',
        clientId: '550e8400-e29b-41d4-a716-446655440000',
        tenantId: 'common',
      });
      expect(component.oauthStatus).toBe('polling');
      expect(component.deviceCodeInfo).not.toBeNull();
      expect(component.activeOAuthRequestId).toBe('rid-123');
    });

    it('shows error if client_id is empty', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;

      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { tenant_id: 'common' },
      });

      expect(component.error).toContain('Client ID and Tenant ID are required');
      expect(component.oauthStatus).toBeNull();
    });

    it('shows error if tenant_id is empty', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;

      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { client_id: '550e8400-e29b-41d4-a716-446655440000' },
      });

      expect(component.error).toContain('Client ID and Tenant ID are required');
      expect(component.oauthStatus).toBeNull();
    });

    it('returns immediately if oauthStatus is starting', async () => {
      await component.ngOnInit();
      component.oauthStatus = 'starting';
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockClear();

      await component.handleStartOAuth({
        svc: component.services.find((s) => s.service === 'sharepoint')!,
        credentials: { client_id: 'uuid', tenant_id: 'common' },
      });

      expect(invokeSpy).not.toHaveBeenCalledWith('start_sharepoint_oauth', expect.anything());
    });

    it('returns immediately if oauthStatus is polling', async () => {
      await component.ngOnInit();
      component.oauthStatus = 'polling';
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockClear();

      await component.handleStartOAuth({
        svc: component.services.find((s) => s.service === 'sharepoint')!,
        credentials: { client_id: 'uuid', tenant_id: 'common' },
      });

      expect(invokeSpy).not.toHaveBeenCalledWith('start_sharepoint_oauth', expect.anything());
    });

    it('sets oauthStatus to starting before invoke', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;
      let statusDuringInvoke: string | null = null;

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_sharepoint_oauth') {
          statusDuringInvoke = component.oauthStatus;
          return {
            user_code: 'CODE',
            verification_uri: 'https://example.com',
            expires_in: 900,
            request_id: 'rid',
          };
        }
        return undefined;
      };

      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { client_id: '550e8400-e29b-41d4-a716-446655440000', tenant_id: 'common' },
      });

      expect(statusDuringInvoke).toBe('starting');
    });

    it('captures oauthProjectAtStart', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_sharepoint_oauth') {
          return {
            user_code: 'CODE',
            verification_uri: 'https://example.com',
            expires_in: 900,
            request_id: 'rid',
          };
        }
        return undefined;
      };

      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { client_id: '550e8400-e29b-41d4-a716-446655440000', tenant_id: 'common' },
      });

      expect(component.activeOAuthRequestId).toBe('rid');
    });
  });

  describe('Slack OAuth flow (ADR-071)', () => {
    function slackSvc(): IntegrationStatusEntry {
      return {
        service: 'slack',
        enabled: false,
        configured: false,
        display_name: 'Slack',
        description: 'Team messaging',
        auth_fields: [
          {
            key: 'access_token',
            label: 'Slack Access Token',
            field_type: 'password',
            placeholder: 'xoxe.xoxp-...',
            oauth_flow: true,
            optional: false,
          },
        ],
        current_values: {},
        oauth_provider_label: 'Slack',
      } as IntegrationStatusEntry;
    }

    it('invokes start_slack_oauth with project only and renders no device code', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_slack_oauth') {
          return { request_id: 'sl-rid-1' };
        }
        if (cmd === 'list_projects') {
          return { projects: [], active_project: 'test-project' };
        }
        if (cmd === 'get_integrations') {
          return cloneMockIntegrations();
        }
        return undefined;
      };

      await component.handleStartOAuth({ svc: slackSvc(), credentials: {} });

      expect(invokeSpy).toHaveBeenCalledWith('start_slack_oauth', {
        project: 'test-project',
      });
      expect(invokeSpy).not.toHaveBeenCalledWith('start_sharepoint_oauth', expect.anything());
      expect(component.oauthStatus).toBe('polling');
      expect(component.oauthService).toBe('slack');
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBe('sl-rid-1');
    });

    it('awaiting_redirect event exposes the redirect URI, terminal events clear it', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'sl-rid-2';
      component.oauthService = 'slack';

      mockTauri.dispatchEvent('slack_oauth_progress', {
        status: 'awaiting_redirect',
        message: 'http://localhost:41739/callback',
        request_id: 'sl-rid-2',
      });
      expect(component.oauthRedirectUri).toBe('http://localhost:41739/callback');
      expect(component.oauthStatus).toBe('awaiting_redirect');

      mockTauri.dispatchEvent('slack_oauth_progress', {
        status: 'error',
        message: 'token exchange failed: invalid_code',
        request_id: 'sl-rid-2',
      });
      expect(component.oauthRedirectUri).toBeNull();
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
    });

    it('ignores slack progress events with a foreign request_id', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'sl-rid-3';
      component.oauthService = 'slack';

      mockTauri.dispatchEvent('slack_oauth_progress', {
        status: 'awaiting_redirect',
        message: 'http://localhost:41739/callback',
        request_id: 'someone-else',
      });
      expect(component.oauthRedirectUri).toBeNull();
    });

    it('handleCancelOAuth dispatches cancel_slack_oauth for an active slack flow', async () => {
      await component.ngOnInit();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      component.oauthService = 'slack';
      component.oauthRedirectUri = 'http://localhost:41739/callback';

      await component.handleCancelOAuth();

      expect(invokeSpy).toHaveBeenCalledWith('cancel_slack_oauth');
      expect(component.oauthService).toBeNull();
      expect(component.oauthStatus).toBeNull();
    });

    it('success event reloads integrations, auto-enables slack, and requests restart', async () => {
      setupWithSlack();
      await component.ngOnInit();
      component.activeOAuthRequestId = 'sl-rid-4';
      component.oauthService = 'slack';
      (component as unknown as { oauthProjectAtStart: string | null }).oauthProjectAtStart =
        'test-project';
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const restartSpy = vi.spyOn(projectState, 'requestRestart');

      mockTauri.dispatchEvent('slack_oauth_progress', {
        status: 'success',
        message: '',
        request_id: 'sl-rid-4',
      });
      await vi.waitFor(() => expect(restartSpy).toHaveBeenCalled());
      expect(invokeSpy).toHaveBeenCalledWith('get_integrations', expect.anything());
      expect(component.oauthRedirectUri).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
    });
  });

  describe('Slack features', () => {
    const FILE_UPLOAD_OFF = { id: 'file_upload', label: 'File sending', enabled: false };
    const FILE_UPLOAD_ON = { id: 'file_upload', label: 'File sending', enabled: true };
    let features: (typeof FILE_UPLOAD_OFF)[];

    function slackService(configured: boolean): Record<string, unknown> {
      return {
        service: 'slack',
        enabled: true,
        configured,
        display_name: 'Slack',
        description: 'Team messaging',
        auth_fields: [
          {
            key: 'access_token',
            label: 'Slack Access Token',
            field_type: 'password',
            placeholder: 'xoxe.xoxp-...',
            oauth_flow: true,
          },
        ],
        current_values: {},
        oauth_provider_label: 'Slack',
      };
    }

    function setupSlackFeatures(configured: boolean): void {
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              active_project: 'test-project',
            };
          case 'get_integrations':
            return { services: [slackService(configured)], os: [] };
          case 'get_slack_features':
            return features;
          case 'start_slack_oauth':
            return { request_id: 'sl-feat-1' };
          default:
            return base(cmd, args);
        }
      };
    }

    async function render(): Promise<void> {
      await component.ngOnInit();
      component.toggleExpand('slack');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();
    }

    function testId(id: string): HTMLElement | null {
      return fixture.nativeElement.querySelector(`[data-testid="${id}"]`);
    }

    beforeEach(() => {
      features = [FILE_UPLOAD_OFF];
    });

    it('loads the features of a signed-in Slack for the active project', async () => {
      setupSlackFeatures(true);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.ngOnInit();

      expect(invokeSpy).toHaveBeenCalledWith('get_slack_features', { project: 'test-project' });
      expect(component.slackFeatures()).toEqual([FILE_UPLOAD_OFF]);
    });

    it('shows no features and asks for none while Slack is not signed in', async () => {
      setupSlackFeatures(false);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.ngOnInit();

      expect(invokeSpy).not.toHaveBeenCalledWith('get_slack_features', expect.anything());
      expect(component.slackFeatures()).toEqual([]);
    });

    it('renders an Enable button for a feature that is not enabled', async () => {
      setupSlackFeatures(true);
      await render();

      expect(testId('integrations-slack-features')?.textContent).toContain('File sending');
      expect(testId('integrations-slack-feature-enable-file_upload')?.textContent).toContain(
        'Enable'
      );
      expect(testId('integrations-slack-feature-enabled-file_upload')).toBeNull();
    });

    it('renders an enabled feature without an Enable button', async () => {
      features = [FILE_UPLOAD_ON];
      setupSlackFeatures(true);
      await render();

      expect(testId('integrations-slack-feature-enabled-file_upload')).toBeTruthy();
      expect(testId('integrations-slack-feature-enable-file_upload')).toBeNull();
    });

    it('starts the Slack sign-in with the feature when Enable is clicked', async () => {
      setupSlackFeatures(true);
      await render();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      testId('integrations-slack-feature-enable-file_upload')?.click();
      await vi.waitFor(() =>
        expect(invokeSpy).toHaveBeenCalledWith('start_slack_oauth', {
          project: 'test-project',
          enableFeature: 'file_upload',
        })
      );
      await vi.waitFor(() => expect(component.oauthStatus).toBe('polling'));
      expect(component.oauthService).toBe('slack');
    });

    it('does not start a second flow while one is running', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      component.oauthStatus = 'polling';
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.handleEnableSlackFeature(component.services[0], 'file_upload');

      expect(invokeSpy).not.toHaveBeenCalledWith('start_slack_oauth', expect.anything());
    });

    it('shows the readable refusal inline and never raises the banner error', async () => {
      setupSlackFeatures(true);
      await render();
      await component.handleEnableSlackFeature(component.services[0], 'file_upload');
      const refusal =
        'Slack did not allow enabling file sending. The rest of the Slack integration keeps working.';

      mockTauri.dispatchEvent('slack_oauth_progress', {
        status: 'error',
        message: refusal,
        request_id: 'sl-feat-1',
      });
      fixture.detectChanges();
      await fixture.whenStable();

      expect(component.slackFeatureError()).toBe(refusal);
      expect(testId('integrations-slack-feature-error')?.textContent).toContain(refusal);
      expect(testId('integrations-oauth-reauth-banner')).toBeNull();
      expect(component.error).toBe('');
    });

    it('clears the refusal when Enable is clicked again', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      await component.handleEnableSlackFeature(component.services[0], 'file_upload');
      mockTauri.dispatchEvent('slack_oauth_progress', {
        status: 'error',
        message: 'refused',
        request_id: 'sl-feat-1',
      });
      await vi.waitFor(() => expect(component.slackFeatureError()).toBe('refused'));

      await component.handleEnableSlackFeature(component.services[0], 'file_upload');

      expect(component.slackFeatureError()).toBe('');
    });

    function dispatchSlack(status: string, message = ''): void {
      mockTauri.dispatchEvent('slack_oauth_progress', {
        status,
        message,
        request_id: 'sl-feat-1',
      });
    }

    it('shows a failed plain sign-in inline so a reconnect is never silent', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      await component.handleStartOAuth({ svc: component.services[0], credentials: {} });

      dispatchSlack('error', 'token exchange failed: invalid_code');
      await vi.waitFor(() =>
        expect(component.slackFeatureError()).toBe('token exchange failed: invalid_code')
      );
    });

    it('names the feature when the user cancels an enable', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      await component.handleEnableSlackFeature(component.services[0], 'file_upload');

      await component.handleCancelOAuth();
      dispatchSlack('cancelled', 'OAuth flow cancelled');
      await Promise.resolve();

      expect(component.slackFeatureError()).toBe(
        'Enabling file sending was cancelled. The rest of the Slack integration keeps working.'
      );
    });

    it('names the feature when the backend reports the enable as cancelled', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      await component.handleEnableSlackFeature(component.services[0], 'file_upload');

      dispatchSlack('cancelled', 'OAuth flow cancelled');

      await vi.waitFor(() =>
        expect(component.slackFeatureError()).toBe(
          'Enabling file sending was cancelled. The rest of the Slack integration keeps working.'
        )
      );
    });

    it('does not claim a cancelled enable for a cancelled plain sign-in', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      await component.handleStartOAuth({ svc: component.services[0], credentials: {} });

      dispatchSlack('cancelled', 'OAuth flow cancelled');
      await Promise.resolve();

      expect(component.slackFeatureError()).toBe('');
    });

    it('refreshes the features and asks for a restart after a successful enable', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      await component.handleEnableSlackFeature(component.services[0], 'file_upload');
      features = [FILE_UPLOAD_ON];
      const restartSpy = vi.spyOn(projectState, 'requestRestart');

      dispatchSlack('success');
      await vi.waitFor(() => expect(restartSpy).toHaveBeenCalled());

      expect(component.slackFeatures()).toEqual([FILE_UPLOAD_ON]);
      expect(component.slackFeatureError()).toBe('');
    });

    it('says so when a successful sign-in still lacks the requested feature', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      await component.handleEnableSlackFeature(component.services[0], 'file_upload');
      const restartSpy = vi.spyOn(projectState, 'requestRestart');

      dispatchSlack('success');
      await vi.waitFor(() => expect(restartSpy).toHaveBeenCalled());

      expect(component.slackFeatureError()).toBe(
        'Slack signed in but did not grant file sending. The rest of the Slack integration keeps working.'
      );
    });

    it('clears an old refusal after a later successful plain sign-in', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      component.slackFeatureError.set('Slack did not allow enabling file sending.');
      await component.handleStartOAuth({ svc: component.services[0], credentials: {} });
      const restartSpy = vi.spyOn(projectState, 'requestRestart');

      dispatchSlack('success');
      await vi.waitFor(() => expect(restartSpy).toHaveBeenCalled());

      expect(component.slackFeatureError()).toBe('');
    });

    it('ignores a second sign-in while one is starting', async () => {
      setupSlackFeatures(true);
      await component.ngOnInit();
      component.oauthStatus = 'starting';
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.handleStartOAuth({ svc: component.services[0], credentials: {} });

      expect(invokeSpy).not.toHaveBeenCalledWith('start_slack_oauth', expect.anything());
    });

    it('treats a missing feature list as empty', async () => {
      setupSlackFeatures(true);
      features = undefined as unknown as typeof features;

      await component.ngOnInit();

      expect(component.slackFeatures()).toEqual([]);
    });
  });

  describe('Slack message footer', () => {
    let footer: { enabled: boolean; locked_by_org: boolean };
    let setError: string | null;
    let slackConfigured = false;

    function setup(configured: boolean): void {
      slackConfigured = configured;
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        switch (cmd) {
          case 'list_projects':
            return {
              projects: [{ name: 'test-project', dir: '/tmp/test' }],
              active_project: 'test-project',
            };
          case 'get_integrations':
            return {
              services: [
                {
                  service: 'slack',
                  enabled: true,
                  configured,
                  display_name: 'Slack',
                  description: 'Team messaging',
                  auth_fields: [],
                  current_values: {},
                  oauth_provider_label: 'Slack',
                },
              ],
              os: [],
            };
          case 'get_slack_features':
            return [];
          case 'get_slack_message_footer':
            return footer;
          case 'set_slack_message_footer':
            if (setError) throw new Error(setError);
            footer = { ...footer, enabled: args?.['enabled'] as boolean };
            return footer;
          default:
            return base(cmd, args);
        }
      };
    }

    async function render(): Promise<void> {
      await component.ngOnInit();
      component.toggleExpand('slack');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();
      fixture.detectChanges();
      // The footer loads its value after mounting, outside what whenStable waits for.
      if (slackConfigured) {
        await vi.waitFor(() => {
          fixture.detectChanges();
          expect(testId('slack-message-footer')).not.toBeNull();
        });
      }
    }

    function testId(id: string): HTMLElement | null {
      return fixture.nativeElement.querySelector(`[data-testid="${id}"]`);
    }

    function checkbox(): HTMLInputElement {
      return testId('slack-message-footer-checkbox') as HTMLInputElement;
    }

    beforeEach(() => {
      footer = { enabled: true, locked_by_org: false };
      setError = null;
    });

    it('shows the checkbox checked and editable by default', async () => {
      setup(true);
      await render();

      expect(testId('slack-message-footer')?.textContent).toContain('Footer under agent messages');
      expect(checkbox().checked).toBe(true);
      expect(checkbox().disabled).toBe(false);
      expect(testId('slack-message-footer-locked-note')).toBeNull();
    });

    it('shows the checkbox unchecked when the stored choice is off', async () => {
      footer = { enabled: false, locked_by_org: false };
      setup(true);
      await render();

      expect(checkbox().checked).toBe(false);
    });

    it('disables the checkbox and names the organization when the policy locks it', async () => {
      footer = { enabled: false, locked_by_org: true };
      setup(true);
      await render();

      expect(checkbox().checked).toBe(false);
      expect(checkbox().disabled).toBe(true);
      expect(testId('slack-message-footer-locked-note')?.textContent).toContain(
        'Set by your organization'
      );
    });

    it('is not shown while Slack is not signed in', async () => {
      setup(false);
      await render();

      expect(testId('slack-message-footer')).toBeNull();
    });

    it('stores the new choice for the project when the box is unchecked', async () => {
      setup(true);
      await render();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      checkbox().click();

      await vi.waitFor(() =>
        expect(invokeSpy).toHaveBeenCalledWith('set_slack_message_footer', {
          project: 'test-project',
          enabled: false,
        })
      );
      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(checkbox().checked).toBe(false);
      });
    });

    it('shows the refusal and reloads the stored value when saving fails', async () => {
      setup(true);
      setError = 'The Slack message footer is set by your organization and cannot be changed here.';
      await render();

      checkbox().click();

      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(testId('slack-message-footer-error')?.textContent).toContain(
          'set by your organization'
        );
      });
      expect(checkbox().checked).toBe(true);
    });
  });

  describe('GitHub OAuth flow', () => {
    it('invokes start_github_oauth with project (no client_id/tenant_id)', async () => {
      await component.ngOnInit();
      const githubSvc = component.services.find((s) => s.service === 'github')!;
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_github_oauth') {
          return {
            user_code: 'WDJB-MJHT',
            verification_uri: 'https://github.com/login/device',
            expires_in: 900,
            request_id: 'gh-rid-1',
          };
        }
        if (cmd === 'list_projects') {
          return { projects: [], active_project: 'test-project' };
        }
        if (cmd === 'get_integrations') {
          return cloneMockIntegrations();
        }
        return undefined;
      };

      await component.handleStartOAuth({ svc: githubSvc, credentials: {} });

      expect(invokeSpy).toHaveBeenCalledWith('start_github_oauth', {
        project: 'test-project',
      });
      expect(invokeSpy).not.toHaveBeenCalledWith('start_sharepoint_oauth', expect.anything());
      expect(component.oauthStatus).toBe('polling');
      expect(component.oauthService).toBe('github');
      expect(component.deviceCodeInfo).not.toBeNull();
      expect(component.activeOAuthRequestId).toBe('gh-rid-1');
    });

    it('github_oauth_progress polling event sets device code info', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'gh-rid-2';
      component.oauthService = 'github';

      mockTauri.dispatchEvent('github_oauth_progress', {
        status: 'polling',
        message: 'Waiting for sign-in',
        request_id: 'gh-rid-2',
      });

      expect(component.oauthStatus).toBe('polling');
      expect(component.oauthStatusMessage).toBe('Waiting for sign-in');
    });

    it('github_oauth_progress success clears device code + resets oauthService', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'gh-rid-3';
      component.oauthService = 'github';
      component.deviceCodeInfo = {
        user_code: 'X',
        verification_uri: 'https://github.com/login/device',
        expires_in: 900,
        request_id: 'gh-rid-3',
      };

      mockTauri.dispatchEvent('github_oauth_progress', {
        status: 'success',
        message: 'Authentication successful',
        request_id: 'gh-rid-3',
      });

      await Promise.resolve();
      await Promise.resolve();

      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
      expect(component.oauthService).toBeNull();
    });

    it('github_oauth_progress error clears device code + resets oauthService', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'gh-rid-4';
      component.oauthService = 'github';
      component.deviceCodeInfo = {
        user_code: 'X',
        verification_uri: 'https://github.com/login/device',
        expires_in: 900,
        request_id: 'gh-rid-4',
      };

      mockTauri.dispatchEvent('github_oauth_progress', {
        status: 'error',
        message: 'Device flow not enabled on Speedwave GitHub OAuth App.',
        request_id: 'gh-rid-4',
      });

      expect(component.oauthStatus).toBe('error');
      expect(component.oauthStatusMessage).toContain('Device flow');
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
      expect(component.oauthService).toBeNull();
    });

    it('second click while polling early-returns for GitHub', async () => {
      await component.ngOnInit();
      const githubSvc = component.services.find((s) => s.service === 'github')!;
      component.oauthStatus = 'polling';
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockClear();

      await component.handleStartOAuth({ svc: githubSvc, credentials: {} });

      expect(invokeSpy).not.toHaveBeenCalledWith('start_github_oauth', expect.anything());
    });

    it('handleCancelOAuth dispatches cancel_github_oauth when oauthService is github', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'gh-rid-5';
      component.oauthService = 'github';
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      await component.handleCancelOAuth();

      expect(invokeSpy).toHaveBeenCalledWith('cancel_github_oauth');
      expect(invokeSpy).not.toHaveBeenCalledWith('cancel_sharepoint_oauth', expect.anything());
      expect(component.activeOAuthRequestId).toBeNull();
      expect(component.oauthService).toBeNull();
    });

    it('github_oauth_progress listener cleanup on destroy', async () => {
      await component.ngOnInit();
      expect(mockTauri.listenHandlers['github_oauth_progress']).toBeDefined();

      component.ngOnDestroy();
      expect(mockTauri.listenHandlers['github_oauth_progress']).toBeUndefined();
    });
  });

  describe('handleCancelOAuth()', () => {
    it('invokes cancel command and clears state', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'rid';
      component.oauthStatus = 'polling';
      component.deviceCodeInfo = {
        user_code: 'CODE',
        verification_uri: 'https://example.com',
        expires_in: 900,
        request_id: 'rid',
      };

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleCancelOAuth();

      expect(invokeSpy).toHaveBeenCalledWith('cancel_sharepoint_oauth');
      expect(component.activeOAuthRequestId).toBeNull();
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.oauthStatus).toBeNull();
      expect(component.oauthStatusMessage).toBe('');
    });
  });

  describe('OAuth progress events', () => {
    it('success event triggers loadIntegrations and auto-enable', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'rid-success';
      (component as unknown as { oauthProjectAtStart: string | null }).oauthProjectAtStart =
        'test-project';

      const afterOAuthIntegrations = cloneMockIntegrations();
      afterOAuthIntegrations.services = afterOAuthIntegrations.services.map((s) =>
        s.service === 'sharepoint' ? { ...s, configured: true, enabled: false } : s
      );
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [], active_project: 'test-project' };
          case 'get_integrations':
            return afterOAuthIntegrations;
          default:
            return undefined;
        }
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      mockTauri.dispatchEvent('sharepoint_oauth_progress', {
        status: 'success',
        message: 'Authentication successful',
        request_id: 'rid-success',
      });
      await fixture.whenStable();

      expect(component.oauthStatus).toBe('success');
      expect(component.deviceCodeInfo).toBeNull();
      expect(invokeSpy).toHaveBeenCalledWith('set_integration_enabled', {
        project: 'test-project',
        service: 'sharepoint',
        enabled: true,
      });
    });

    it('ignores events with mismatched request_id', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'current-rid';

      mockTauri.dispatchEvent('sharepoint_oauth_progress', {
        status: 'success',
        message: 'Auth OK',
        request_id: 'stale-rid',
      });
      await fixture.whenStable();

      expect(component.oauthStatus).toBeNull();
    });

    it('error event clears deviceCodeInfo and activeOAuthRequestId', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'rid-err';
      component.deviceCodeInfo = {
        user_code: 'CODE',
        verification_uri: 'https://example.com',
        expires_in: 900,
        request_id: 'rid-err',
      };

      mockTauri.dispatchEvent('sharepoint_oauth_progress', {
        status: 'error',
        message: 'Authorization was declined',
        request_id: 'rid-err',
      });
      await fixture.whenStable();

      expect(component.oauthStatus).toBe('error');
      expect(component.oauthStatusMessage).toBe('Authorization was declined');
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
    });

    it('expired event clears deviceCodeInfo and activeOAuthRequestId', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'rid-exp';

      mockTauri.dispatchEvent('sharepoint_oauth_progress', {
        status: 'expired',
        message: 'Device code expired',
        request_id: 'rid-exp',
      });
      await fixture.whenStable();

      expect(component.oauthStatus).toBe('expired');
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
    });

    it('cancelled event clears deviceCodeInfo and activeOAuthRequestId', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'rid-cancel';

      mockTauri.dispatchEvent('sharepoint_oauth_progress', {
        status: 'cancelled',
        message: 'OAuth flow cancelled',
        request_id: 'rid-cancel',
      });
      await fixture.whenStable();

      expect(component.oauthStatus).toBe('cancelled');
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
    });
  });

  describe('retry after error', () => {
    it('can start new flow after previous failed', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;

      component.oauthStatus = 'error';
      component.activeOAuthRequestId = null;
      component.oauthStatus = null;

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_sharepoint_oauth') {
          return {
            user_code: 'NEW-CODE',
            verification_uri: 'https://example.com',
            expires_in: 900,
            request_id: 'new-rid',
          };
        }
        return undefined;
      };

      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { client_id: '550e8400-e29b-41d4-a716-446655440000', tenant_id: 'common' },
      });

      expect(component.oauthStatus).toBe('polling');
      expect(component.deviceCodeInfo?.user_code).toBe('NEW-CODE');
    });
  });

  describe('autoEnableIfConfigured shared by save and OAuth', () => {
    it('auto-enable used by handleSaveCredentials', async () => {
      await component.ngOnInit();

      const afterSaveIntegrations = cloneMockIntegrations();
      afterSaveIntegrations.services = afterSaveIntegrations.services.map((s) =>
        s.service === 'sharepoint' ? { ...s, configured: true, enabled: false } : s
      );
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [], active_project: 'test-project' };
          case 'get_integrations':
            return afterSaveIntegrations;
          default:
            return undefined;
        }
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.handleSaveCredentials({
        svc: component.services.find((s) => s.service === 'sharepoint')!,
        credentials: { client_id: 'uuid', tenant_id: 'common', site_id: 'site' },
        mappings: null,
      });
      expect(invokeSpy).toHaveBeenCalledWith('set_integration_enabled', {
        project: 'test-project',
        service: 'sharepoint',
        enabled: true,
      });
    });

    it('does not auto-enable if not configured (e.g. site_id missing)', async () => {
      await component.ngOnInit();

      const afterOAuth = cloneMockIntegrations();
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'list_projects':
            return { projects: [], active_project: 'test-project' };
          case 'get_integrations':
            return afterOAuth;
          default:
            return undefined;
        }
      };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      component.activeOAuthRequestId = 'rid-partial';
      (component as unknown as { oauthProjectAtStart: string | null }).oauthProjectAtStart =
        'test-project';
      mockTauri.dispatchEvent('sharepoint_oauth_progress', {
        status: 'success',
        message: 'Auth OK',
        request_id: 'rid-partial',
      });
      await fixture.whenStable();

      expect(invokeSpy).not.toHaveBeenCalledWith(
        'set_integration_enabled',
        expect.objectContaining({
          service: 'sharepoint',
          enabled: true,
        })
      );
    });
  });

  describe('OAuth listener cleanup', () => {
    it('cleans up OAuth listener on destroy', async () => {
      await component.ngOnInit();
      expect(mockTauri.listenHandlers['sharepoint_oauth_progress']).toBeDefined();

      component.ngOnDestroy();
      expect(mockTauri.listenHandlers['sharepoint_oauth_progress']).toBeUndefined();
    });
  });

  describe('handleStartOAuth stale nonce', () => {
    it('discards stale result if nonce changed during await', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_sharepoint_oauth') {
          await component.handleCancelOAuth();
          return {
            user_code: 'STALE',
            verification_uri: 'https://example.com',
            expires_in: 900,
            request_id: 'stale-rid',
          };
        }
        return undefined;
      };

      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { client_id: '550e8400-e29b-41d4-a716-446655440000', tenant_id: 'common' },
      });

      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
      expect(component.oauthStatus).toBeNull();
    });
  });

  describe('double-click prevention', () => {
    it('second handleStartOAuth call returns early due to guard', async () => {
      await component.ngOnInit();
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;

      const pendingFirstFlow = createDeferred<unknown>();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'start_sharepoint_oauth') return pendingFirstFlow.promise;
        return undefined;
      };

      const firstCall = component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { client_id: '550e8400-e29b-41d4-a716-446655440000', tenant_id: 'common' },
      });

      expect(component.oauthStatus).toBe('starting');

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockClear();
      await component.handleStartOAuth({
        svc: sharepointSvc,
        credentials: { client_id: '550e8400-e29b-41d4-a716-446655440000', tenant_id: 'common' },
      });

      expect(invokeSpy).not.toHaveBeenCalledWith('start_sharepoint_oauth', expect.anything());

      pendingFirstFlow.resolve({
        user_code: 'CODE',
        verification_uri: 'https://example.com',
        expires_in: 900,
        request_id: 'rid',
      });
      await firstCall;
    });
  });

  describe('cancel button visibility in starting state', () => {
    it('expanding sharepoint while oauthStatus is starting renders the service-card child', async () => {
      await component.ngOnInit();
      component.oauthStatus = 'starting';
      component.toggleExpand('sharepoint');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();

      const serviceCards = fixture.nativeElement.querySelectorAll('app-service-card');
      expect(component.oauthStatus).toBe('starting');
      expect(serviceCards.length).toBeGreaterThan(0);
    });
  });

  describe('success event after project switch', () => {
    it('aborts auto-enable when project changed between start and success', async () => {
      await component.ngOnInit();
      component.activeOAuthRequestId = 'rid-switch';
      (component as unknown as { oauthProjectAtStart: string | null }).oauthProjectAtStart =
        'original-project';

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      mockTauri.dispatchEvent('sharepoint_oauth_progress', {
        status: 'success',
        message: 'Auth OK',
        request_id: 'rid-switch',
      });
      await fixture.whenStable();

      expect(invokeSpy).not.toHaveBeenCalledWith(
        'set_integration_enabled',
        expect.objectContaining({ service: 'sharepoint' })
      );
      expect(component.oauthStatus).toBe('success');
      expect(component.deviceCodeInfo).toBeNull();
      expect(component.activeOAuthRequestId).toBeNull();
    });
  });

  describe('validateOsIntegrations() migration banner', () => {
    it('calls validate_os_integrations_on_startup on init', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.ngOnInit();
      await component.runInitialOsValidation();

      expect(invokeSpy).toHaveBeenCalledWith(
        'validate_os_integrations_on_startup',
        expect.objectContaining({ project: 'test-project' })
      );
    });

    it('populates osIntegrationsAutoDisabled from validator response', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'validate_os_integrations_on_startup') {
          return [
            {
              service: 'calendar',
              previous_enabled: true,
              new_enabled: false,
              reason:
                'Calendar access is turned off for Speedwave. To turn it on, allow Speedwave in System Settings > Privacy & Security > Calendars, or run in Terminal:\ntccutil reset Calendar pl.speedwave.desktop\nThen click the toggle again.',
            },
            {
              service: 'mail',
              previous_enabled: true,
              new_enabled: false,
              reason:
                'Mail access is turned off for Speedwave. To turn it on, allow Speedwave to control Mail in System Settings > Privacy & Security > Automation, or run in Terminal:\ntccutil reset AppleEvents pl.speedwave.desktop\nThen click the toggle again. The reset makes macOS ask again for every app Speedwave controls.',
            },
          ];
        }
        if (cmd === 'list_projects') {
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            active_project: 'test-project',
          };
        }
        if (cmd === 'get_integrations') return cloneMockIntegrations();
        if (cmd === 'list_available_ides') return [];
        if (cmd === 'get_selected_ide') return null;
        return undefined;
      };
      await component.ngOnInit();
      await component.runInitialOsValidation();

      expect(component.osIntegrationsAutoDisabled.length).toBe(2);
      expect(component.osIntegrationsAutoDisabled[0].service).toBe('calendar');
      expect(component.osIntegrationsAutoDisabled[0].reason).toContain(
        'tccutil reset Calendar pl.speedwave.desktop'
      );
      expect(component.osIntegrationsAutoDisabled[1].service).toBe('mail');
      expect(component.osIntegrationsAutoDisabled[1].reason).toContain(
        'tccutil reset AppleEvents pl.speedwave.desktop'
      );
    });

    it('renders banner with one entry per auto-disabled service', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'validate_os_integrations_on_startup') {
          return [
            {
              service: 'calendar',
              previous_enabled: true,
              new_enabled: false,
              reason: 'tccutil reset Calendar pl.speedwave.desktop',
            },
          ];
        }
        if (cmd === 'list_projects') {
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            active_project: 'test-project',
          };
        }
        if (cmd === 'get_integrations') return cloneMockIntegrations();
        if (cmd === 'list_available_ides') return [];
        if (cmd === 'get_selected_ide') return null;
        return undefined;
      };
      await component.ngOnInit();
      await component.runInitialOsValidation();
      fixture.detectChanges();

      const bannerEl = fixture.nativeElement.querySelector(
        '[data-testid="integrations-os-auto-disabled"]'
      );
      expect(bannerEl).toBeTruthy();
      expect(bannerEl.textContent).toContain('calendar');
      expect(bannerEl.textContent).toContain('tccutil reset Calendar pl.speedwave.desktop');
    });

    it('does not render banner when no integrations were auto-disabled', async () => {
      await component.ngOnInit();
      await component.runInitialOsValidation();
      fixture.detectChanges();

      const bannerEl = fixture.nativeElement.querySelector(
        '[data-testid="integrations-os-auto-disabled"]'
      );
      expect(bannerEl).toBeFalsy();
    });

    it('dismissOsIntegrationsAutoDisabled clears the banner', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'validate_os_integrations_on_startup') {
          return [
            {
              service: 'reminders',
              previous_enabled: true,
              new_enabled: false,
              reason: 'tccutil reset Reminders pl.speedwave.desktop',
            },
          ];
        }
        if (cmd === 'list_projects') {
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            active_project: 'test-project',
          };
        }
        if (cmd === 'get_integrations') return cloneMockIntegrations();
        if (cmd === 'list_available_ides') return [];
        if (cmd === 'get_selected_ide') return null;
        return undefined;
      };
      await component.ngOnInit();
      await component.runInitialOsValidation();
      expect(component.osIntegrationsAutoDisabled.length).toBe(1);

      component.dismissOsIntegrationsAutoDisabled();

      expect(component.osIntegrationsAutoDisabled.length).toBe(0);
      fixture.detectChanges();
      const bannerEl = fixture.nativeElement.querySelector(
        '[data-testid="integrations-os-auto-disabled"]'
      );
      expect(bannerEl).toBeFalsy();
    });

    it('handles validator errors non-fatally', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'validate_os_integrations_on_startup') {
          throw new Error('boom');
        }
        if (cmd === 'list_projects') {
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            active_project: 'test-project',
          };
        }
        if (cmd === 'get_integrations') return cloneMockIntegrations();
        if (cmd === 'list_available_ides') return [];
        if (cmd === 'get_selected_ide') return null;
        return undefined;
      };
      await component.ngOnInit();
      await component.runInitialOsValidation();

      expect(component.osIntegrationsAutoDisabled).toEqual([]);
      expect(component.services.length).toBeGreaterThan(0);
      expect(component.error).toBe('');
    });
  });

  describe('LoggerService — TCC validation + toggle observability', () => {
    it('logs info on validateOsIntegrations start', async () => {
      await component.ngOnInit();
      await component.runInitialOsValidation();

      expect(mockLogger.info).toHaveBeenCalledWith(
        expect.stringContaining('validateOsIntegrations start project=test-project')
      );
    });

    it('logs info "no auto-disabled" when validator returns empty list', async () => {
      await component.ngOnInit();
      await component.runInitialOsValidation();

      expect(mockLogger.info).toHaveBeenCalledWith(
        expect.stringContaining('no auto-disabled services')
      );
      expect(mockLogger.warn).not.toHaveBeenCalled();
      expect(mockLogger.error).not.toHaveBeenCalled();
    });

    it('logs warn per auto-disabled service with reason text', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'validate_os_integrations_on_startup') {
          return [
            {
              service: 'calendar',
              previous_enabled: true,
              new_enabled: false,
              reason: 'tccutil reset Calendar pl.speedwave.desktop',
            },
            {
              service: 'mail',
              previous_enabled: true,
              new_enabled: false,
              reason: 'tccutil reset AppleEvents pl.speedwave.desktop',
            },
          ];
        }
        if (cmd === 'list_projects') {
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            active_project: 'test-project',
          };
        }
        if (cmd === 'get_integrations') return cloneMockIntegrations();
        if (cmd === 'list_available_ides') return [];
        if (cmd === 'get_selected_ide') return null;
        return undefined;
      };
      await component.ngOnInit();
      await component.runInitialOsValidation();

      expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('os.calendar'));
      expect(mockLogger.warn).toHaveBeenCalledWith(
        expect.stringContaining('tccutil reset Calendar pl.speedwave.desktop')
      );
      expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('os.mail'));
      expect(mockLogger.warn).toHaveBeenCalledWith(
        expect.stringContaining('tccutil reset AppleEvents pl.speedwave.desktop')
      );
      expect(mockLogger.info).toHaveBeenCalledWith(
        expect.stringContaining('auto-disabled 2 service(s)')
      );
    });

    it('logs error when validator throws (non-fatal path)', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'validate_os_integrations_on_startup') {
          throw new Error('boom');
        }
        if (cmd === 'list_projects') {
          return {
            projects: [{ name: 'test-project', dir: '/tmp/test' }],
            active_project: 'test-project',
          };
        }
        if (cmd === 'get_integrations') return cloneMockIntegrations();
        if (cmd === 'list_available_ides') return [];
        if (cmd === 'get_selected_ide') return null;
        return undefined;
      };
      await component.ngOnInit();
      await component.runInitialOsValidation();

      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.stringContaining('validateOsIntegrations failed')
      );
      expect(mockLogger.error).toHaveBeenCalledWith(expect.stringContaining('boom'));
    });

    it('logs info on os toggle click and persist', async () => {
      await component.ngOnInit();
      await component.runInitialOsValidation();
      const calendarOs = component.osIntegrations.find((o) => o.service === 'reminders');
      if (!calendarOs) {
        throw new Error('test fixture must include an os service');
      }

      const fakeEvent = new Event('click');
      vi.spyOn(fakeEvent, 'stopPropagation');
      mockLogger.info.mockClear();

      await component.onOsToggleClick(calendarOs, fakeEvent);

      expect(mockLogger.info).toHaveBeenCalledWith(expect.stringContaining('os toggle clicked'));
      expect(mockLogger.info).toHaveBeenCalledWith(
        expect.stringContaining(`service=${calendarOs.service}`)
      );
    });

    it('logs warn on os toggle failure with reverted state and reason', async () => {
      await component.ngOnInit();
      await component.runInitialOsValidation();
      const osSvc = component.osIntegrations[0];

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'set_os_integration_enabled') {
          throw new Error(
            'Calendar access is turned off for Speedwave. To turn it on, allow Speedwave in System Settings > Privacy & Security > Calendars, or run in Terminal:\ntccutil reset Calendar pl.speedwave.desktop'
          );
        }
        return undefined;
      };
      const fakeEvent = new Event('click');
      vi.spyOn(fakeEvent, 'stopPropagation');
      mockLogger.warn.mockClear();

      await component.onOsToggleClick(osSvc, fakeEvent);

      expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('os toggle failed'));
      expect(mockLogger.warn).toHaveBeenCalledWith(expect.stringContaining('reason='));
      expect(mockLogger.warn).toHaveBeenCalledWith(
        expect.stringContaining('tccutil reset Calendar pl.speedwave.desktop')
      );
    });
  });

  describe('SharePoint re-authorisation banner', () => {
    beforeEach(async () => {
      await component.ngOnInit();
    });

    it('renders the banner when sharepoint is expanded and reports scope_mismatch', async () => {
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;
      sharepointSvc.configured = true;
      sharepointSvc.oauth_action_required = 'scope_mismatch';

      component.toggleExpand('sharepoint');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();

      const banner = fixture.nativeElement.querySelector(
        '[data-testid="integrations-oauth-reauth-banner"]'
      );
      expect(banner).toBeTruthy();
      const button = fixture.nativeElement.querySelector(
        '[data-testid="integrations-oauth-reauth-button"]'
      );
      expect(button).toBeTruthy();
    });

    it('renders the banner even when sharepoint reads as NOT configured (stale providerData)', async () => {
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;
      sharepointSvc.configured = false;
      sharepointSvc.oauth_action_required = 'scope_mismatch';

      component.toggleExpand('sharepoint');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(
        fixture.nativeElement.querySelector('[data-testid="integrations-oauth-reauth-banner"]')
      ).toBeTruthy();
    });

    it('does NOT render the banner when oauth_action_required is undefined', async () => {
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;
      sharepointSvc.configured = true;
      sharepointSvc.oauth_action_required = undefined;

      component.toggleExpand('sharepoint');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(
        fixture.nativeElement.querySelector('[data-testid="integrations-oauth-reauth-banner"]')
      ).toBeFalsy();
    });

    it('renders the banner for ANY service the backend flags (gate is flag-driven)', async () => {
      const gitlabSvc = component.services.find((s) => s.service === 'gitlab')!;
      gitlabSvc.configured = true;
      (gitlabSvc as { oauth_action_required?: string }).oauth_action_required = 'scope_mismatch';

      component.toggleExpand('gitlab');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();

      const banner = fixture.nativeElement.querySelector(
        '[data-testid="integrations-oauth-reauth-banner"]'
      );
      expect(banner).toBeTruthy();
      expect(banner.textContent).toContain('GitLab');
    });

    it('clicking the re-authorise button invokes handleStartOAuth with the stored current_values', async () => {
      const sharepointSvc = component.services.find((s) => s.service === 'sharepoint')!;
      sharepointSvc.configured = true;
      sharepointSvc.oauth_action_required = 'scope_mismatch';
      sharepointSvc.current_values = {
        client_id: 'stored-client',
        tenant_id: 'stored-tenant',
      };

      const handleStartOAuthSpy = vi.spyOn(component, 'handleStartOAuth').mockResolvedValue();

      component.toggleExpand('sharepoint');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      await fixture.whenStable();

      const button = fixture.nativeElement.querySelector(
        '[data-testid="integrations-oauth-reauth-button"]'
      ) as HTMLButtonElement | null;
      expect(button).toBeTruthy();
      button!.click();

      expect(handleStartOAuthSpy).toHaveBeenCalledWith({
        svc: sharepointSvc,
        credentials: { client_id: 'stored-client', tenant_id: 'stored-tenant' },
      });
    });
  });

  describe('mountFor() — ADR-060 read-only token mount', () => {
    const entry = (over: Partial<IntegrationStatusEntry>): IntegrationStatusEntry => ({
      service: 'sharepoint',
      enabled: true,
      configured: true,
      display_name: 'SharePoint',
      description: '',
      auth_fields: [],
      current_values: {},
      ...over,
    });

    it('returns :ro for SharePoint (no :rw — OAuth refresh is host-side per ADR-060)', () => {
      expect(component.mountFor(entry({ service: 'sharepoint' }))).toBe(':ro');
    });

    it('returns :ro for every other built-in worker', () => {
      for (const service of ['gitlab', 'redmine', 'github', 'atlassian', 'office', 'slack']) {
        expect(component.mountFor(entry({ service }))).toBe(':ro');
      }
    });

    it('returns the placeholder dash when the service is not configured', () => {
      expect(component.mountFor(entry({ service: 'sharepoint', configured: false }))).toBe('—');
    });
  });
});
