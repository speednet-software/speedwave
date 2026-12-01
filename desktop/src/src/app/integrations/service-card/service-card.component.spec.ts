import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { ServiceCardComponent } from './service-card.component';
import { IntegrationStatusEntry } from '../../models/integration';
import { TauriService } from '../../services/tauri.service';
import { MockTauriService } from '../../testing/mock-tauri.service';

function makeGitlabSvc(): IntegrationStatusEntry {
  return {
    service: 'gitlab',
    enabled: true,
    configured: true,
    display_name: 'GitLab',
    description: 'Code hosting',
    auth_fields: [
      {
        key: 'token',
        label: 'Personal Access Token',
        field_type: 'password',
        placeholder: 'glpat-...',
        oauth_flow: false,
        optional: false,
      },
      {
        key: 'host_url',
        label: 'GitLab URL',
        field_type: 'url',
        placeholder: 'https://gitlab.com',
        oauth_flow: false,
        optional: false,
      },
    ],
    current_values: { token: 'existing-token', host_url: 'https://gitlab.com' },
    mappings: undefined,
  };
}

function makeRedmineSvc(): IntegrationStatusEntry {
  return {
    service: 'redmine',
    enabled: false,
    configured: false,
    display_name: 'Redmine',
    description: 'Project management',
    auth_fields: [
      {
        key: 'api_key',
        label: 'API Key',
        field_type: 'password',
        placeholder: 'abcdef1234567890...',
        oauth_flow: false,
        optional: false,
      },
      {
        key: 'host_url',
        label: 'Redmine URL',
        field_type: 'url',
        placeholder: 'https://redmine.company.com',
        oauth_flow: false,
        optional: false,
      },
      {
        key: 'project_id',
        label: 'Project ID',
        field_type: 'text',
        placeholder: 'my-project',
        oauth_flow: false,
        optional: true,
      },
    ],
    current_values: {},
    mappings: undefined,
  };
}

function makeSharepointSvc(): IntegrationStatusEntry {
  return {
    service: 'sharepoint',
    enabled: false,
    configured: false,
    display_name: 'SharePoint',
    description: 'Microsoft 365 document management',
    auth_fields: [
      {
        key: 'access_token',
        label: 'Access Token',
        field_type: 'password',
        placeholder: 'eyJ0...',
        oauth_flow: true,
        optional: false,
      },
      {
        key: 'refresh_token',
        label: 'Refresh Token',
        field_type: 'password',
        placeholder: '0.AR...',
        oauth_flow: true,
        optional: false,
      },
      {
        key: 'client_id',
        label: 'Client ID',
        field_type: 'text',
        placeholder: '00000000-0000-...',
        oauth_flow: false,
        optional: false,
      },
      {
        key: 'tenant_id',
        label: 'Tenant ID',
        field_type: 'text',
        placeholder: '00000000-0000-...',
        oauth_flow: false,
        optional: false,
      },
      {
        key: 'site_id',
        label: 'Site ID',
        field_type: 'text',
        placeholder: 'acme.sharepoint.com:/sites/Marketing:',
        oauth_flow: false,
        optional: false,
        hint: 'Mind both colons: one after the hostname and one at the end.',
      },
    ],
    current_values: {},
    mappings: undefined,
  };
}

function makeSlackSvc(over: Partial<IntegrationStatusEntry> = {}): IntegrationStatusEntry {
  return {
    service: 'slack',
    enabled: false,
    configured: false,
    display_name: 'Slack',
    description: 'Team messaging and notifications',
    auth_fields: [
      {
        key: 'access_token',
        label: 'Slack Access Token',
        field_type: 'password',
        placeholder: 'xoxe.xoxp-...',
        oauth_flow: true,
        optional: false,
      },
      {
        key: 'refresh_token',
        label: 'Refresh Token',
        field_type: 'password',
        placeholder: 'xoxe-1-...',
        oauth_flow: true,
        optional: false,
      },
    ],
    current_values: {},
    mappings: undefined,
    oauth_provider_label: 'Slack',
    ...over,
  };
}

describe('ServiceCardComponent', () => {
  let component: ServiceCardComponent;
  let fixture: ComponentFixture<ServiceCardComponent>;
  let tauri: MockTauriService;

  beforeEach(async () => {
    tauri = new MockTauriService();
    await TestBed.configureTestingModule({
      imports: [ServiceCardComponent],
      providers: [{ provide: TauriService, useValue: tauri }],
    }).compileComponents();

    fixture = TestBed.createComponent(ServiceCardComponent);
    component = fixture.componentInstance;
    fixture.componentRef.setInput('svc', makeGitlabSvc());
  });

  it('should create', () => {
    fixture.detectChanges();
    expect(component).toBeTruthy();
  });

  it('should render service name and description', () => {
    fixture.detectChanges();
    const el = fixture.nativeElement;
    expect(el.querySelector('[data-testid="service-name"]').textContent).toContain('GitLab');
    expect(el.querySelector('[data-testid="card-description"]').textContent).toContain(
      'Code hosting'
    );
  });

  describe('service-badge', () => {
    it('renders badge span with text when badge is set', () => {
      fixture.componentRef.setInput('svc', { ...makeGitlabSvc(), badge: 'BETA' });
      fixture.detectChanges();
      const badgeEl = fixture.nativeElement.querySelector('[data-testid="service-badge"]');
      expect(badgeEl).not.toBeNull();
      expect(badgeEl.textContent.trim()).toBe('BETA');
    });

    it('does not render badge span when badge is absent', () => {
      fixture.componentRef.setInput('svc', { ...makeGitlabSvc(), badge: undefined });
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="service-badge"]')).toBeNull();
    });
  });

  it('should show configured badge when configured', () => {
    fixture.detectChanges();
    const badge = fixture.nativeElement.querySelector('[data-testid="badge"]');
    expect(badge.textContent.trim()).toBe('Configured');
    expect(badge.getAttribute('data-status')).toBe('configured');
  });

  it('should show not-configured badge when not configured', () => {
    fixture.componentRef.setInput('svc', makeRedmineSvc());
    fixture.detectChanges();
    const badge = fixture.nativeElement.querySelector('[data-testid="badge"]');
    expect(badge.textContent.trim()).toBe('Not Configured');
    expect(badge.getAttribute('data-status')).toBe('not-configured');
  });

  it('should NOT disable toggle when service is not configured', () => {
    fixture.componentRef.setInput('svc', makeRedmineSvc());
    fixture.detectChanges();
    const checkbox = fixture.nativeElement.querySelector('input[type="checkbox"]');
    const toggle = fixture.nativeElement.querySelector('[data-testid="toggle"]');
    expect(checkbox.disabled).toBe(false);
    expect(toggle.getAttribute('data-disabled')).toBeNull();
  });

  it('should NOT disable toggle when service is configured', () => {
    fixture.detectChanges();
    const checkbox = fixture.nativeElement.querySelector('input[type="checkbox"]');
    const toggle = fixture.nativeElement.querySelector('[data-testid="toggle"]');
    expect(checkbox.disabled).toBe(false);
    expect(toggle.getAttribute('data-disabled')).toBeNull();
  });

  it('should emit toggleExpand (not toggleService) when toggle clicked on unconfigured service', () => {
    fixture.componentRef.setInput('svc', makeRedmineSvc());
    fixture.detectChanges();
    const expandSpy = vi.spyOn(component.toggleExpand, 'emit');
    const toggleSpy = vi.spyOn(component.toggleService, 'emit');
    const checkbox = fixture.nativeElement.querySelector('input[type="checkbox"]');
    checkbox.dispatchEvent(new Event('change'));
    expect(expandSpy).toHaveBeenCalledWith('redmine');
    expect(toggleSpy).not.toHaveBeenCalled();
  });

  it('should reset checkbox to false when toggle clicked on unconfigured service', () => {
    fixture.componentRef.setInput('svc', makeRedmineSvc());
    fixture.detectChanges();
    const checkbox = fixture.nativeElement.querySelector('input[type="checkbox"]');
    checkbox.checked = true;
    checkbox.dispatchEvent(new Event('change'));
    expect(checkbox.checked).toBe(false);
  });

  it('should not show card-body when not expanded', () => {
    fixture.componentRef.setInput('expanded', false);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="card-body"]')).toBeNull();
  });

  it('should show card-body when expanded', () => {
    fixture.componentRef.setInput('expanded', true);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="card-body"]')).not.toBeNull();
  });

  it('should emit toggleExpand when header button is clicked', () => {
    fixture.detectChanges();
    const spy = vi.spyOn(component.toggleExpand, 'emit');
    fixture.nativeElement.querySelector('[data-testid="card-header-btn"]').click();
    expect(spy).toHaveBeenCalledWith('gitlab');
  });

  it('should emit toggleService on checkbox change', () => {
    fixture.detectChanges();
    const spy = vi.spyOn(component.toggleService, 'emit');
    const checkbox = fixture.nativeElement.querySelector('input[type="checkbox"]');
    checkbox.dispatchEvent(new Event('change'));
    expect(spy).toHaveBeenCalledTimes(1);
    const payload = spy.mock.calls[0][0];
    expect(payload).toBeDefined();
    if (!payload) throw new Error('expected payload');
    expect(payload.svc).toBe(component.svc());
  });

  describe('getFieldValue()', () => {
    it('returns current_values when no edit', () => {
      expect(component.getFieldValue('token')).toBe('existing-token');
    });

    it('returns edited value when present', () => {
      component.editedValues = { token: 'edited-token' };
      expect(component.getFieldValue('token')).toBe('edited-token');
    });

    it('returns empty string when no value anywhere', () => {
      fixture.componentRef.setInput('svc', { ...makeGitlabSvc(), current_values: {} });
      expect(component.getFieldValue('token')).toBe('');
    });
  });

  describe('onFieldInput()', () => {
    it('stores edited value', () => {
      const event = { target: { value: 'new-val' } } as unknown as Event;
      component.onFieldInput('token', event);
      expect(component.editedValues['token']).toBe('new-val');
    });
  });

  describe('onSave()', () => {
    it('emits saveCredentials with credentials', () => {
      component.editedValues = { token: 'glpat-new' };
      const spy = vi.spyOn(component.saveCredentials, 'emit');
      const event = { preventDefault: vi.fn() } as unknown as Event;
      component.onSave(event);
      expect(event.preventDefault).toHaveBeenCalled();
      expect(spy).toHaveBeenCalledWith({
        svc: component.svc(),
        credentials: { token: 'glpat-new' },
        mappings: null,
      });
    });

    it('does not emit when no credentials entered', () => {
      const spy = vi.spyOn(component.saveCredentials, 'emit');
      const event = { preventDefault: vi.fn() } as unknown as Event;
      component.onSave(event);
      expect(spy).not.toHaveBeenCalled();
    });

    it('clears editedValues after emit', () => {
      component.editedValues = { token: 'glpat-new' };
      const event = { preventDefault: vi.fn() } as unknown as Event;
      component.onSave(event);
      expect(component.editedValues).toEqual({});
    });
  });

  it('should emit deleteCredentials when remove button is clicked', () => {
    fixture.componentRef.setInput('expanded', true);
    fixture.detectChanges();
    const spy = vi.spyOn(component.deleteCredentials, 'emit');
    const removeBtn = fixture.nativeElement.querySelector(
      '[data-testid="integrations-remove-gitlab"]'
    );
    removeBtn.click();
    expect(spy).toHaveBeenCalledWith(component.svc());
  });

  it('should set correct data-testid attribute', () => {
    fixture.detectChanges();
    const card = fixture.nativeElement.querySelector('[data-testid="integrations-service-gitlab"]');
    expect(card).not.toBeNull();
  });

  describe('GitLab connection test', () => {
    const testButton = (): HTMLButtonElement | null =>
      fixture.nativeElement.querySelector('[data-testid="gitlab-test-button"]');
    const type = (index: number, value: string): void => {
      const input = fixture.nativeElement.querySelectorAll('[data-testid="auth-field-input"]')[
        index
      ] as HTMLInputElement;
      input.value = value;
      input.dispatchEvent(new Event('input'));
      fixture.detectChanges();
    };

    it('offers the test for GitLab when a project is known', () => {
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('project', 'proj');
      fixture.detectChanges();
      expect(testButton()).not.toBeNull();
    });

    it('offers no test without a project or for another service', () => {
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      expect(testButton()).toBeNull();

      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('project', 'proj');
      fixture.detectChanges();
      expect(testButton()).toBeNull();
    });

    it('tests the typed address and token and saves nothing', async () => {
      const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
      tauri.invokeHandler = async (cmd, args) => {
        calls.push({ cmd, args });
        return {
          tested_host_url: 'https://typed.example.com',
          api: { ok: true, error: null },
          git: { ok: true, error: null },
          repos: [],
        };
      };
      const saved: unknown[] = [];
      component.saveCredentials.subscribe((e) => saved.push(e));
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('project', 'proj');
      fixture.detectChanges();
      type(0, 'glpat-typed');
      type(1, 'https://typed.example.com');

      testButton()?.click();
      await fixture.whenStable();

      expect(calls).toEqual([
        {
          cmd: 'test_gitlab_connection',
          args: { project: 'proj', hostUrl: 'https://typed.example.com', token: 'glpat-typed' },
        },
      ]);
      expect(saved).toEqual([]);
    });

    it('tests the saved address and leaves the token to the saved one when only the address is shown', async () => {
      const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
      tauri.invokeHandler = async (cmd, args) => {
        calls.push({ cmd, args });
        throw new Error('stop');
      };
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('project', 'proj');
      fixture.detectChanges();

      testButton()?.click();
      await fixture.whenStable();

      expect(calls[0].args).toEqual({
        project: 'proj',
        hostUrl: 'https://gitlab.com',
        token: null,
      });
    });
  });

  describe('terminal-minimal restyle', () => {
    it('wraps the card in ring-1 and does not use border', () => {
      fixture.detectChanges();
      const card = fixture.nativeElement.querySelector(
        '[data-testid="integrations-service-gitlab"]'
      );
      expect(card.classList.contains('ring-1')).toBe(true);
      expect(card.classList.contains('rounded')).toBe(true);
      expect(card.classList.contains('border')).toBe(false);
    });

    it('renders a status dot in the header', () => {
      fixture.detectChanges();
      const dot = fixture.nativeElement.querySelector('[data-testid="status-dot-gitlab"]');
      expect(dot).not.toBeNull();
      expect(dot.getAttribute('aria-hidden')).toBe('true');
    });

    it('does not place border-b inside the rounded wrapper when expanded', () => {
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const body = fixture.nativeElement.querySelector('[data-testid="card-body"]');
      expect(body.classList.contains('border-t')).toBe(false);
      expect(body.classList.contains('border-b')).toBe(false);
    });

    it('marks dot "connected" for enabled + configured service', () => {
      fixture.detectChanges();
      const card = fixture.nativeElement.querySelector(
        '[data-testid="integrations-service-gitlab"]'
      );
      expect(card.getAttribute('data-status-dot')).toBe('connected');
    });

    it('marks dot "configuring" for an OAuth "starting" state', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('oauthStatus', 'starting');
      fixture.detectChanges();
      const card = fixture.nativeElement.querySelector(
        '[data-testid="integrations-service-sharepoint"]'
      );
      expect(card.getAttribute('data-status-dot')).toBe('configuring');
    });

    it('marks dot "error" when OAuth status is error', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('oauthStatus', 'error');
      fixture.detectChanges();
      const card = fixture.nativeElement.querySelector(
        '[data-testid="integrations-service-sharepoint"]'
      );
      expect(card.getAttribute('data-status-dot')).toBe('error');
    });

    it('marks dot "disabled" when service is idle and unconfigured', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.detectChanges();
      const card = fixture.nativeElement.querySelector(
        '[data-testid="integrations-service-redmine"]'
      );
      expect(card.getAttribute('data-status-dot')).toBe('disabled');
    });
  });

  describe('OAuth fields', () => {
    it('does not render inputs for oauth_flow fields', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const el = fixture.nativeElement;
      expect(el.querySelector('#sharepoint-access_token')).toBeNull();
      expect(el.querySelector('#sharepoint-refresh_token')).toBeNull();
    });

    it('renders non-oauth fields for sharepoint', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const el = fixture.nativeElement;
      expect(el.querySelector('#sharepoint-client_id')).not.toBeNull();
      expect(el.querySelector('#sharepoint-tenant_id')).not.toBeNull();
      expect(el.querySelector('#sharepoint-site_id')).not.toBeNull();
    });

    it('marks all visible SharePoint inputs as required', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const inputs = fixture.nativeElement.querySelectorAll('[data-testid="auth-field-input"]');
      expect(inputs.length).toBe(3);
      for (const input of inputs) {
        expect(input.required).toBe(true);
      }
    });

    it('shows oauth section for sharepoint when expanded', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="oauth-section"]')).not.toBeNull();
    });

    it('slack: all-OAuth card renders Sign in with Slack and no Save button', () => {
      fixture.componentRef.setInput('svc', makeSlackSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const el = fixture.nativeElement;
      expect(el.querySelectorAll('[data-testid="auth-field-input"]').length).toBe(0);
      expect(el.querySelector('[data-testid="oauth-section"]')).not.toBeNull();
      expect(el.textContent).toContain('Sign in with Slack');
      expect(el.querySelector('[data-testid="integrations-save-slack"]')).toBeNull();
      expect(component.oauthPrerequisitesMet()).toBe(true);
    });

    it('provider label comes from the descriptor SSOT with a neutral fallback', () => {
      fixture.componentRef.setInput('svc', makeSlackSvc());
      fixture.detectChanges();
      expect(component.oauthProviderLabel()).toBe('Slack');

      fixture.componentRef.setInput('svc', makeSlackSvc({ oauth_provider_label: undefined }));
      fixture.detectChanges();
      expect(component.oauthProviderLabel()).toBe('provider');
    });

    it('passes redirectUri through to the oauth-connect hint', () => {
      fixture.componentRef.setInput('svc', makeSlackSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('oauthStatus', 'awaiting_redirect');
      fixture.componentRef.setInput('redirectUri', 'http://localhost:41739/callback');
      fixture.detectChanges();
      expect(fixture.nativeElement.textContent).toContain('http://localhost:41739/callback');
    });

    it('shows the workspace identity hint when oauth_identity is present', () => {
      fixture.componentRef.setInput(
        'svc',
        makeSlackSvc({ configured: true, oauth_identity: 'Speednet · U123' })
      );
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const identity = fixture.nativeElement.querySelector('[data-testid="oauth-identity"]');
      expect(identity).not.toBeNull();
      expect(identity.textContent).toContain('Connected to Speednet · U123');
    });

    it('omits the identity hint when oauth_identity is absent', () => {
      fixture.componentRef.setInput('svc', makeSlackSvc({ configured: true }));
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="oauth-identity"]')).toBeNull();
    });

    it('does not show oauth section for non-oauth services', () => {
      fixture.componentRef.setInput('svc', makeGitlabSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="oauth-section"]')).toBeNull();
    });

    it('does not show oauth section for redmine', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="oauth-section"]')).toBeNull();
    });

    it('renders hint under field when AuthField.hint is set', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const hint = fixture.nativeElement.querySelector('[data-testid="auth-field-hint"]');
      expect(hint).not.toBeNull();
      expect(hint.textContent).toContain('both colons');
      const input: HTMLInputElement = fixture.nativeElement.querySelector('#sharepoint-site_id');
      expect(input.getAttribute('aria-describedby')).toBe('sharepoint-site_id-hint');
    });

    it('does not render hint when AuthField.hint is undefined', () => {
      fixture.componentRef.setInput('svc', makeGitlabSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="auth-field-hint"]')).toBeNull();
    });
  });

  describe('onStartOAuth()', () => {
    it('emits startOAuth with fresh form values (non-oauth only)', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      component.editedValues = {
        client_id: 'my-client',
        tenant_id: 'my-tenant',
        site_id: 'my-site',
      };
      const spy = vi.spyOn(component.startOAuth, 'emit');
      component.onStartOAuth();
      expect(spy).toHaveBeenCalledTimes(1);
      const payload = spy.mock.calls[0][0];
      expect(payload).toBeDefined();
      if (!payload) throw new Error('expected payload');
      expect(payload.credentials).toEqual({
        client_id: 'my-client',
        tenant_id: 'my-tenant',
        site_id: 'my-site',
      });
      expect(payload.credentials['access_token']).toBeUndefined();
      expect(payload.credentials['refresh_token']).toBeUndefined();
    });

    it('emits startOAuth with current_values merged', () => {
      fixture.componentRef.setInput('svc', {
        ...makeSharepointSvc(),
        current_values: { client_id: 'saved-client', tenant_id: 'saved-tenant' },
      });
      component.editedValues = { site_id: 'new-site' };
      const spy = vi.spyOn(component.startOAuth, 'emit');
      component.onStartOAuth();
      const payload = spy.mock.calls[0][0];
      expect(payload).toBeDefined();
      if (!payload) throw new Error('expected payload');
      expect(payload.credentials['client_id']).toBe('saved-client');
      expect(payload.credentials['tenant_id']).toBe('saved-tenant');
      expect(payload.credentials['site_id']).toBe('new-site');
    });
  });

  describe('cancelOAuth', () => {
    it('emits cancelOAuth on cancel click', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('oauthStatus', 'starting');
      fixture.detectChanges();
      const spy = vi.spyOn(component.cancelOAuth, 'emit');
      const cancelBtn = fixture.nativeElement.querySelector('[data-testid="btn-cancel-oauth"]');
      cancelBtn.click();
      expect(spy).toHaveBeenCalledTimes(1);
    });
  });

  describe('openVerificationUrl', () => {
    it('emits on open link click', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('deviceCodeInfo', {
        user_code: 'ABCD1234',
        verification_uri: 'https://microsoft.com/devicelogin',
        expires_in: 900,
        request_id: 'test-rid',
      });
      fixture.componentRef.setInput('oauthStatus', 'polling');
      fixture.detectChanges();
      const spy = vi.spyOn(component.openVerificationUrl, 'emit');
      const link = fixture.nativeElement.querySelector('[data-testid="btn-link"]');
      link.click();
      expect(spy).toHaveBeenCalledWith('https://microsoft.com/devicelogin');
    });
  });

  describe('verification URL display', () => {
    it('shows copyable verification URL next to open button', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('deviceCodeInfo', {
        user_code: 'CODE123',
        verification_uri: 'https://microsoft.com/devicelogin',
        expires_in: 900,
        request_id: 'rid',
      });
      fixture.componentRef.setInput('oauthStatus', 'polling');
      fixture.detectChanges();
      const urlEl = fixture.nativeElement.querySelector('[data-testid="verification-url"]');
      expect(urlEl).not.toBeNull();
      expect(urlEl.textContent).toContain('https://microsoft.com/devicelogin');
    });
  });

  describe('device code display', () => {
    it('displays user code when deviceCodeInfo is provided', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('deviceCodeInfo', {
        user_code: 'XYZW9876',
        verification_uri: 'https://microsoft.com/devicelogin',
        expires_in: 900,
        request_id: 'test-rid',
      });
      fixture.componentRef.setInput('oauthStatus', 'polling');
      fixture.detectChanges();
      const codeEl = fixture.nativeElement.querySelector('[data-testid="user-code"]');
      expect(codeEl).not.toBeNull();
      expect(codeEl.textContent).toContain('XYZW9876');
    });

    it('shows polling status when polling', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('deviceCodeInfo', {
        user_code: 'CODE',
        verification_uri: 'https://example.com',
        expires_in: 900,
        request_id: 'rid',
      });
      fixture.componentRef.setInput('oauthStatus', 'polling');
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="polling-status"]')).not.toBeNull();
    });
  });

  describe('optional fields', () => {
    it('appends (optional) to label for optional fields', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const el = fixture.nativeElement;
      expect(el.querySelector('label[for="redmine-api_key"]').textContent).not.toContain(
        '(optional)'
      );
      expect(el.querySelector('label[for="redmine-host_url"]').textContent).not.toContain(
        '(optional)'
      );
      expect(el.querySelector('label[for="redmine-project_id"]').textContent).toContain(
        '(optional)'
      );
    });

    it('does not mark optional fields as required', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      const el = fixture.nativeElement;
      expect(el.querySelector('#redmine-api_key').required).toBe(true);
      expect(el.querySelector('#redmine-host_url').required).toBe(true);
      expect(el.querySelector('#redmine-project_id').required).toBe(false);
    });

    it('onSave sends empty string for cleared optional fields', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      component.editedValues = { project_id: '' };
      const spy = vi.spyOn(component.saveCredentials, 'emit');
      component.onSave(new Event('submit'));
      expect(spy).toHaveBeenCalledTimes(1);
      const payload = spy.mock.calls[0][0];
      expect(payload).toBeDefined();
      if (!payload) throw new Error('expected payload');
      expect(payload.credentials['project_id']).toBe('');
    });

    it('onSave does not send empty string for cleared required fields', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      component.editedValues = { api_key: '', host_url: 'https://example.com' };
      const spy = vi.spyOn(component.saveCredentials, 'emit');
      component.onSave(new Event('submit'));
      expect(spy).toHaveBeenCalledTimes(1);
      const payload = spy.mock.calls[0][0];
      expect(payload).toBeDefined();
      if (!payload) throw new Error('expected payload');
      expect(payload.credentials['api_key']).toBeUndefined();
      expect(payload.credentials['host_url']).toBe('https://example.com');
    });
  });

  describe('setup-hint', () => {
    it('shows setup-hint when not configured and not expanded', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', false);
      fixture.detectChanges();
      const hint = fixture.nativeElement.querySelector('[data-testid="setup-hint"]');
      expect(hint).not.toBeNull();
      expect(hint.textContent).toContain('Click to set up credentials');
    });

    it('hides setup-hint when configured', () => {
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="setup-hint"]')).toBeNull();
    });

    it('hides setup-hint when expanded (even if not configured)', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="setup-hint"]')).toBeNull();
    });

    it('emits toggleExpand with service name when setup-hint is clicked', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', false);
      fixture.detectChanges();
      const spy = vi.spyOn(component.toggleExpand, 'emit');
      const hint = fixture.nativeElement.querySelector('[data-testid="setup-hint"]');
      hint.click();
      expect(spy).toHaveBeenCalledWith('redmine');
    });

    it('emits toggleExpand on Enter key', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', false);
      fixture.detectChanges();
      const spy = vi.spyOn(component.toggleExpand, 'emit');
      const hint = fixture.nativeElement.querySelector('[data-testid="setup-hint"]');
      hint.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
      expect(spy).toHaveBeenCalledWith('redmine');
    });

    it('emits toggleExpand on Space key and prevents default', () => {
      fixture.componentRef.setInput('svc', makeRedmineSvc());
      fixture.componentRef.setInput('expanded', false);
      fixture.detectChanges();
      const spy = vi.spyOn(component.toggleExpand, 'emit');
      const hint = fixture.nativeElement.querySelector('[data-testid="setup-hint"]');
      const event = new KeyboardEvent('keydown', { key: ' ', cancelable: true });
      hint.dispatchEvent(event);
      expect(spy).toHaveBeenCalledWith('redmine');
      expect(event.defaultPrevented).toBe(true);
    });
  });

  describe('success/error messages', () => {
    it('shows success message', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('oauthStatus', 'success');
      fixture.detectChanges();
      const el = fixture.nativeElement.querySelector('[data-testid="oauth-success"]');
      expect(el).not.toBeNull();
      expect(el.textContent).toContain('Authentication successful');
    });

    it('shows error message', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('oauthStatus', 'error');
      fixture.componentRef.setInput('oauthStatusMessage', 'Something went wrong');
      fixture.detectChanges();
      const el = fixture.nativeElement.querySelector('[data-testid="oauth-error"]');
      expect(el).not.toBeNull();
      expect(el.textContent).toContain('Something went wrong');
    });

    it('shows expired message', () => {
      fixture.componentRef.setInput('svc', makeSharepointSvc());
      fixture.componentRef.setInput('expanded', true);
      fixture.componentRef.setInput('oauthStatus', 'expired');
      fixture.componentRef.setInput('oauthStatusMessage', 'Code expired');
      fixture.detectChanges();
      const el = fixture.nativeElement.querySelector('[data-testid="oauth-error"]');
      expect(el).not.toBeNull();
      expect(el.textContent).toContain('Code expired');
    });
  });
});
