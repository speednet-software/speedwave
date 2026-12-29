import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { RouterModule } from '@angular/router';
import { ProjectSettingsComponent } from './project-settings.component';
import { LlmProviderComponent } from '../../settings/llm-provider/llm-provider.component';
import { SecuritySectionComponent } from '../../settings/security-section/security-section.component';
import { AccessSectionComponent } from '../../settings/access-section/access-section.component';
import { IntegrationsComponent } from '../../integrations/integrations.component';
import { IdeBridgeComponent } from '../../integrations/ide-bridge/ide-bridge.component';
import { PluginsComponent } from '../../plugins/plugins.component';
import { PluginDetailComponent } from '../../plugins/plugin-detail/plugin-detail.component';
import { ProjectGeneralComponent } from '../project-general/project-general.component';
import { ChatStateService } from '../../services/chat-state.service';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ProjectStateService } from '../../services/project-state.service';
import { TauriService } from '../../services/tauri.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { createDeferred } from '../../testing/deferred';
import type { ProjectSection } from '../project-sections';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));

function setupMockTauri(mockTauri: MockTauriService): void {
  mockTauri.invokeHandler = async (cmd: string) => {
    switch (cmd) {
      case 'get_llm_config':
        return { provider: 'anthropic', model: null, base_url: null, default_base_url: null };
      case 'get_auth_status':
        return { api_key_configured: false, oauth_authenticated: false };
      case 'get_access_settings':
        return { read_only: false, read_only_locked: false };
      case 'get_integrations':
        return { services: [], os: [] };
      case 'get_plugins':
        return { plugins: [] };
      case 'list_available_ides':
        return [];
      case 'get_selected_ide':
        return null;
      default:
        return undefined;
    }
  };
}

describe('ProjectSettingsComponent', () => {
  let fixture: ComponentFixture<ProjectSettingsComponent>;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;

  beforeEach(async () => {
    mockTauri = new MockTauriService();
    setupMockTauri(mockTauri);

    await TestBed.configureTestingModule({
      imports: [ProjectSettingsComponent, RouterModule.forRoot([])],
      providers: [{ provide: TauriService, useValue: mockTauri }],
    }).compileComponents();

    projectState = TestBed.inject(ProjectStateService);
    projectState.projects.set([
      { name: 'speedwave', dir: '/Users/m/code/speedwave' },
      { name: 'resql', dir: '/Users/m/code/resql' },
    ]);
    projectState.defaultProject.set('speedwave');
    fixture = TestBed.createComponent(ProjectSettingsComponent);
  });

  function show(project: string, section: ProjectSection, slug: string | null = null): void {
    fixture.componentRef.setInput('project', project);
    fixture.componentRef.setInput('section', section);
    fixture.componentRef.setInput('slug', slug);
    fixture.detectChanges();
  }

  function text(testId: string): string {
    return (fixture.nativeElement.querySelector(`[data-testid="${testId}"]`)?.textContent ?? '')
      .replace(/\s+/g, ' ')
      .trim();
  }

  describe('context bar', () => {
    it('names the project, marks the default project and says other chat tabs stay unchanged', () => {
      show('speedwave', 'general');

      const bar = text('project-context');
      expect(bar).toContain('Settings of speedwave');
      expect(bar).toContain('Changing them does not change chat tabs of other projects.');
      expect(
        fixture.nativeElement.querySelector('[data-testid="project-context-default"]')
      ).not.toBeNull();
    });

    it('shows no default badge for another project', () => {
      show('resql', 'general');

      expect(
        fixture.nativeElement.querySelector('[data-testid="project-context-default"]')
      ).toBeNull();
      expect(text('project-context')).toContain('Settings of resql');
    });

    it('says no chat tab is open when the project has none', () => {
      show('resql', 'general');

      expect(text('project-context-tabs')).toBe('No chat tabs are open in this project.');
    });

    it('counts the chat tabs of the project only', async () => {
      const chat = TestBed.inject(ChatStateService);
      await chat.openTab('resql');
      await chat.openTab('resql');
      await chat.openTab('speedwave');

      show('resql', 'general');

      expect(text('project-context-tabs')).toBe('2 chat tabs of resql keep running.');
    });

    it('uses the singular for one chat tab', async () => {
      await TestBed.inject(ChatStateService).openTab('resql');

      show('resql', 'general');

      expect(text('project-context-tabs')).toBe('1 chat tab of resql keeps running.');
    });
  });

  describe('subsection tabs', () => {
    it('lists the six subsections in order, each linking to the project route', () => {
      show('resql', 'general');

      const tabs = Array.from(
        (fixture.nativeElement as HTMLElement).querySelectorAll('[role="tab"]')
      ) as HTMLAnchorElement[];
      expect(tabs.map((tab) => tab.textContent?.trim())).toEqual([
        'General',
        'LLM provider',
        'Security and PII',
        'Integrations',
        'Plugins',
        'IDE',
      ]);
      expect(tabs.map((tab) => tab.getAttribute('href'))).toEqual([
        '/projects/resql/general',
        '/projects/resql/llm',
        '/projects/resql/security',
        '/projects/resql/integrations',
        '/projects/resql/plugins',
        '/projects/resql/ide',
      ]);
    });

    it('marks the shown subsection as selected', () => {
      show('resql', 'security');

      const selected = Array.from(
        (fixture.nativeElement as HTMLElement).querySelectorAll(
          '[role="tab"][aria-selected="true"]'
        )
      );
      expect(selected.map((tab) => tab.textContent?.trim())).toEqual(['Security and PII']);
    });
  });

  describe('subsections receive the selected project', () => {
    it('General shows the directory and the default state of the project', () => {
      show('resql', 'general');

      const general = fixture.debugElement.query(By.directive(ProjectGeneralComponent));
      expect(general.componentInstance.project()).toBe('resql');
      expect(text('project-dir')).toBe('/Users/m/code/resql');
    });

    it('LLM provider gets the project', () => {
      show('resql', 'llm');

      const llm = fixture.debugElement.query(By.directive(LlmProviderComponent));
      expect(llm.componentInstance.activeProject()).toBe('resql');
    });

    it('Security and PII gives the project to the security and the read-only sections', () => {
      show('resql', 'security');

      const security = fixture.debugElement.query(By.directive(SecuritySectionComponent));
      const access = fixture.debugElement.query(By.directive(AccessSectionComponent));
      expect(security.componentInstance.project()).toBe('resql');
      expect(access.componentInstance.project()).toBe('resql');
    });

    it('Integrations gets the project and reads its integrations', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      show('resql', 'integrations');
      await fixture.whenStable();

      const integrations = fixture.debugElement.query(By.directive(IntegrationsComponent));
      expect(integrations.componentInstance.project()).toBe('resql');
      expect(invokeSpy).toHaveBeenCalledWith('get_integrations', { project: 'resql' });
      expect(fixture.nativeElement.querySelector('app-ide-bridge')).toBeNull();
    });

    it('Plugins gets the project and reads its plugins', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      show('resql', 'plugins');
      await fixture.whenStable();

      const plugins = fixture.debugElement.query(By.directive(PluginsComponent));
      expect(plugins.componentInstance.project()).toBe('resql');
      expect(invokeSpy).toHaveBeenCalledWith('get_plugins', { project: 'resql' });
    });

    it('Plugins shows the detail of one plugin when a slug is given', () => {
      show('resql', 'plugins', 'figma');

      const detail = fixture.debugElement.query(By.directive(PluginDetailComponent));
      expect(detail.componentInstance.project()).toBe('resql');
      expect(detail.componentInstance.slug()).toBe('figma');
      expect(fixture.debugElement.query(By.directive(PluginsComponent))).toBeNull();
    });

    it('IDE shows the IDE bridge', () => {
      show('resql', 'ide');

      expect(fixture.debugElement.query(By.directive(IdeBridgeComponent))).not.toBeNull();
    });

    it('shows one subsection at a time', () => {
      show('resql', 'llm');

      expect(fixture.debugElement.query(By.directive(LlmProviderComponent))).not.toBeNull();
      expect(fixture.debugElement.query(By.directive(SecuritySectionComponent))).toBeNull();
      expect(fixture.debugElement.query(By.directive(ProjectGeneralComponent))).toBeNull();
    });
  });

  describe('project-scoped subsections across a project switch', () => {
    const configs: Record<string, unknown> = {
      'no-llm': {
        provider: 'anthropic',
        model: null,
        base_url: null,
        default_base_url: null,
        providers: [],
      },
      'with-openrouter': {
        provider: 'anthropic',
        model: 'openai/gpt-4o-mini',
        base_url: null,
        default_base_url: null,
        providers: [
          {
            id: 'openrouter',
            kind: 'open_router',
            model: 'openai/gpt-4o-mini',
            has_api_key: true,
            context_tokens: 128000,
          },
        ],
        active: { provider_id: 'openrouter', model: 'openai/gpt-4o-mini' },
      },
    };
    const emptyPolicy = {
      enabled_policies: [],
      forced_policies: [],
      effective_rules: [],
      custom_policies: [],
    };
    let backendProject = 'no-llm';
    let configLoads: string[] = [];
    let policyLoads: string[] = [];
    let authCalls: string[] = [];
    let authStatus: (project: string) => Promise<unknown>;
    let updateLlmConfig: (update: Record<string, unknown>) => Promise<unknown>;
    let updateSecurityPolicy: (project: unknown) => Promise<unknown>;

    function refuseUnlessActive(project: unknown): void {
      if (project != null && project !== backendProject) {
        throw new Error(
          `the active project is now '${backendProject}', not '${String(project)}'; nothing was saved`
        );
      }
    }

    beforeEach(() => {
      backendProject = 'no-llm';
      configLoads = [];
      policyLoads = [];
      authCalls = [];
      authStatus = async () => ({ api_key_configured: false, oauth_authenticated: false });
      updateLlmConfig = async (update) => refuseUnlessActive(update['project']);
      updateSecurityPolicy = async (project) => refuseUnlessActive(project);
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        switch (cmd) {
          case 'get_llm_config': {
            const project = String(args?.['project'] ?? backendProject);
            configLoads.push(project);
            return configs[project];
          }
          case 'get_security_policy':
            policyLoads.push(String(args?.['project'] ?? backendProject));
            return emptyPolicy;
          case 'list_pii_rules':
          case 'list_security_policy_templates':
            return [];
          case 'discover_llm_models':
            return { models: [{ id: 'openai/gpt-4o-mini', context_length: 128000 }] };
          case 'get_auth_status':
            authCalls.push(String(args?.['project']));
            return authStatus(String(args?.['project']));
          case 'update_llm_config':
            return updateLlmConfig(args?.['update'] as Record<string, unknown>);
          case 'update_security_policy':
            return updateSecurityPolicy(args?.['project']);
          default:
            return base(cmd, args);
        }
      };
    });

    async function settle(on: ComponentFixture<ProjectSettingsComponent> = fixture): Promise<void> {
      on.detectChanges();
      await on.whenStable();
      await new Promise((resolve) => setTimeout(resolve));
    }

    async function showProject(project: string, section = 'llm'): Promise<void> {
      backendProject = project;
      fixture.componentRef.setInput('section', section);
      fixture.componentRef.setInput('project', project);
      await settle();
    }

    function llmForm(
      on: ComponentFixture<ProjectSettingsComponent> = fixture
    ): LlmProviderComponent {
      return on.debugElement.query(By.directive(LlmProviderComponent))
        .componentInstance as LlmProviderComponent;
    }

    function securitySection(): SecuritySectionComponent {
      return fixture.debugElement.query(By.directive(SecuritySectionComponent))
        .componentInstance as SecuritySectionComponent;
    }

    it('loads the provider form of the project a switch lands on, keeping nothing from the one it left', async () => {
      await showProject('no-llm');
      const before = llmForm();
      before.onExtraKeyInput(before.extraProviders()[0], 'sk-or-typed-for-the-project-left');

      await showProject('with-openrouter');
      const after = llmForm();

      expect(after).not.toBe(before);
      expect(configLoads).toEqual(['no-llm', 'with-openrouter']);
      const openrouter = after.extraProviders().find((p) => p.id === 'openrouter');
      expect(openrouter?.model).toBe('openai/gpt-4o-mini');
      expect(openrouter?.hasKey).toBe(true);
      expect(openrouter?.contextTokens).toBe(128000);
      expect(openrouter?.keyInput).toBe('');
      expect(openrouter?.keyTouched).toBe(false);
    });

    it('applies a sign-in status that lands after the view is left while the app stays on its project', async () => {
      const late = { api_key_configured: true, oauth_authenticated: true };
      const status = createDeferred();
      authStatus = () => status.promise.then(() => late);
      const applied = vi.spyOn(TestBed.inject(ProjectStateService), 'applyAuthStatus');
      await showProject('no-llm');

      fixture.destroy();
      status.resolve();
      await new Promise((resolve) => setTimeout(resolve));

      expect(authCalls).toEqual(['no-llm']);
      expect(applied).toHaveBeenCalledWith('no-llm', late);
    });

    it('applies a sign-in status to the project it was fetched for', async () => {
      const left = { api_key_configured: true, oauth_authenticated: true };
      const status = createDeferred();
      authStatus = (project) =>
        project === 'no-llm'
          ? status.promise.then(() => left)
          : Promise.resolve({ api_key_configured: false, oauth_authenticated: false });
      const applied = vi.spyOn(TestBed.inject(ProjectStateService), 'applyAuthStatus');

      await showProject('no-llm');
      await showProject('with-openrouter');
      status.resolve();
      await settle();

      expect(authCalls).toEqual(['no-llm', 'with-openrouter']);
      expect(applied).toHaveBeenCalledWith('no-llm', left);
    });

    it('still refreshes the pending changes of a save that lands after the view is left', async () => {
      const save = createDeferred();
      updateLlmConfig = () => save.promise;
      const refresh = vi
        .spyOn(TestBed.inject(PendingChangesService), 'refresh')
        .mockResolvedValue();
      const warn = vi.spyOn(console, 'warn');
      await showProject('with-openrouter');
      const form = llmForm();
      refresh.mockClear();

      const saving = form.saveConfig();
      await settle();
      fixture.destroy();
      save.resolve();
      await saving;

      expect(refresh.mock.calls).toEqual([['with-openrouter']]);
      expect(
        warn.mock.calls.filter((args) => args.some((a) => String(a).includes('NG0953')))
      ).toEqual([]);
    });

    it('refreshes the pending changes of the project a replaced form saved', async () => {
      const save = createDeferred();
      updateLlmConfig = () => save.promise;
      const refresh = vi
        .spyOn(TestBed.inject(PendingChangesService), 'refresh')
        .mockResolvedValue();
      await showProject('with-openrouter');
      const before = llmForm();
      refresh.mockClear();

      const saving = before.saveConfig();
      await settle();
      await showProject('no-llm');
      refresh.mockClear();
      save.resolve();
      await saving;

      expect(refresh.mock.calls).toEqual([['with-openrouter']]);
    });

    it('recreates the security section for the project a switch lands on', async () => {
      await showProject('no-llm', 'security');
      const before = securitySection();

      await showProject('with-openrouter', 'security');

      expect(securitySection()).not.toBe(before);
      expect(policyLoads).toEqual(['no-llm', 'with-openrouter']);
    });

    it('refreshes the pending changes of the project a security save belongs to after a switch', async () => {
      const save = createDeferred();
      const sent: unknown[] = [];
      updateSecurityPolicy = (project) => {
        sent.push(project);
        return save.promise;
      };
      const refresh = vi
        .spyOn(TestBed.inject(PendingChangesService), 'refresh')
        .mockResolvedValue();
      await showProject('with-openrouter', 'security');
      refresh.mockClear();

      const saving = securitySection().save();
      await settle();
      await showProject('no-llm', 'security');
      refresh.mockClear();
      save.resolve();
      await saving;

      expect(sent).toEqual(['with-openrouter']);
      expect(refresh.mock.calls).toEqual([['with-openrouter']]);
    });

    it('still refreshes the pending changes of a security save that lands after the view is left', async () => {
      const save = createDeferred();
      updateSecurityPolicy = () => save.promise;
      const refresh = vi
        .spyOn(TestBed.inject(PendingChangesService), 'refresh')
        .mockResolvedValue();
      await showProject('with-openrouter', 'security');
      refresh.mockClear();

      const saving = securitySection().save();
      await settle();
      fixture.destroy();
      save.resolve();
      await saving;

      expect(refresh.mock.calls).toEqual([['with-openrouter']]);
    });

    it('recreates the forms without the dev-mode warning about a re-created collection', async () => {
      const warn = vi.spyOn(console, 'warn');
      await showProject('no-llm');
      await showProject('with-openrouter');

      const recreationWarnings = warn.mock.calls.filter((args) =>
        args.some((a) => String(a).includes('NG0956'))
      );
      expect(recreationWarnings).toEqual([]);
    });
  });

  describe('a running OAuth flow', () => {
    async function startFlowIn(project: string): Promise<IntegrationsComponent> {
      show(project, 'integrations');
      await fixture.whenStable();
      const integrations = fixture.debugElement.query(By.directive(IntegrationsComponent))
        .componentInstance as IntegrationsComponent;
      integrations.activeOAuthRequestId = 'rid';
      integrations.oauthStatus = 'polling';
      return integrations;
    }

    it('is cancelled when the view moves to another project', async () => {
      await startFlowIn('resql');
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      show('speedwave', 'integrations');
      await fixture.whenStable();

      expect(invokeSpy).toHaveBeenCalledWith('cancel_sharepoint_oauth');
    });

    it('keeps running when the view moves to another subsection of the project', async () => {
      const integrations = await startFlowIn('resql');
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      show('resql', 'llm');
      await fixture.whenStable();

      expect(invokeSpy).not.toHaveBeenCalledWith('cancel_sharepoint_oauth');
      expect(integrations.activeOAuthRequestId).toBe('rid');
    });
  });

  describe('pending changes follow the selected project', () => {
    it('shows the plan of the selected project and of the default project once the view is gone', async () => {
      const pending = TestBed.inject(PendingChangesService);
      expect(pending.shown()).toBe('speedwave');

      show('resql', 'general');
      await fixture.whenStable();
      expect(pending.shown()).toBe('resql');

      show('speedwave', 'general');
      await fixture.whenStable();
      expect(pending.shown()).toBe('speedwave');

      show('resql', 'general');
      await fixture.whenStable();
      fixture.destroy();
      expect(pending.shown()).toBe('speedwave');
    });
  });
});
