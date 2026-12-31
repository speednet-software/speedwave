import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { RouterModule } from '@angular/router';
import { ProjectSettingsComponent } from './project-settings.component';
import { LlmConfigurationsComponent } from '../../settings/llm-configurations/llm-configurations.component';
import { SecuritySectionComponent } from '../../settings/security-section/security-section.component';
import { AccessSectionComponent } from '../../settings/access-section/access-section.component';
import { IntegrationsComponent } from '../../integrations/integrations.component';
import { IdeBridgeComponent } from '../../integrations/ide-bridge/ide-bridge.component';
import { PluginsComponent } from '../../plugins/plugins.component';
import { PluginDetailComponent } from '../../plugins/plugin-detail/plugin-detail.component';
import { ProjectGeneralComponent } from '../project-general/project-general.component';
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

  function clickTestId(testId: string): void {
    (fixture.nativeElement.querySelector(`[data-testid="${testId}"]`) as HTMLElement).click();
  }

  describe('subsection tabs', () => {
    it('lists the six subsections in order, each linking to the project route', () => {
      show('resql', 'general');

      const tabs = Array.from(
        (fixture.nativeElement as HTMLElement).querySelectorAll('[role="tab"]')
      ) as HTMLAnchorElement[];
      expect(tabs.map((tab) => tab.textContent?.trim())).toEqual([
        'General',
        'LLM configurations',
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

      const llm = fixture.debugElement.query(By.directive(LlmConfigurationsComponent));
      expect(llm.componentInstance.project()).toBe('resql');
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

      const ideBridge = fixture.debugElement.query(By.directive(IdeBridgeComponent));
      expect(ideBridge.componentInstance.project()).toBe('resql');
    });

    it('shows one subsection at a time', () => {
      show('resql', 'llm');

      expect(fixture.debugElement.query(By.directive(LlmConfigurationsComponent))).not.toBeNull();
      expect(fixture.debugElement.query(By.directive(SecuritySectionComponent))).toBeNull();
      expect(fixture.debugElement.query(By.directive(ProjectGeneralComponent))).toBeNull();
    });
  });

  describe('project-scoped subsections across a project switch', () => {
    const configurations: Record<string, unknown[]> = {
      'no-llm': [],
      'with-openrouter': [
        {
          id: 'openrouter',
          kind: 'open_router',
          group: 'api_key',
          name: 'OpenRouter',
          base_url: null,
          model: 'openai/gpt-4o-mini',
          context_tokens: 128000,
          has_api_key: true,
          has_custom_headers: false,
          status: 'key_ok',
          works_with: [{ slug: 'claude-code', name: 'Claude Code' }],
          can_sign_in: false,
        },
      ],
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
    let removeConfiguration: (project: unknown) => Promise<unknown>;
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
      removeConfiguration = async (project) => refuseUnlessActive(project);
      updateSecurityPolicy = async (project) => refuseUnlessActive(project);
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        switch (cmd) {
          case 'list_llm_configurations': {
            const project = String(args?.['project'] ?? backendProject);
            configLoads.push(project);
            return { configurations: configurations[project], managed_by_policy: false };
          }
          case 'list_llm_kinds':
          case 'list_llm_pairs':
            return [];
          case 'get_default_llm_pair':
            return null;
          case 'remove_llm_configuration':
            return removeConfiguration(args?.['project']);
          case 'get_security_policy':
            policyLoads.push(String(args?.['project'] ?? backendProject));
            return emptyPolicy;
          case 'list_pii_rules':
          case 'list_security_policy_templates':
            return [];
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
      await settle();
    }

    function llmForm(
      on: ComponentFixture<ProjectSettingsComponent> = fixture
    ): LlmConfigurationsComponent {
      return on.debugElement.query(By.directive(LlmConfigurationsComponent))
        .componentInstance as LlmConfigurationsComponent;
    }

    function securitySection(): SecuritySectionComponent {
      return fixture.debugElement.query(By.directive(SecuritySectionComponent))
        .componentInstance as SecuritySectionComponent;
    }

    it('loads the configurations of the project a switch lands on, keeping nothing from the one it left', async () => {
      await showProject('no-llm');
      const before = llmForm();

      await showProject('with-openrouter');
      const after = llmForm();

      expect(after).not.toBe(before);
      expect(configLoads).toEqual(['no-llm', 'with-openrouter']);
      expect(text('llm-config-openrouter')).toContain('OpenRouter');
    });

    it('still refreshes the pending changes of a removal that lands after the view is left', async () => {
      const removal = createDeferred();
      removeConfiguration = () =>
        removal.promise.then(() => ({ configuration: null, restage_error: null }));
      const refresh = vi
        .spyOn(TestBed.inject(PendingChangesService), 'refresh')
        .mockResolvedValue();
      await showProject('with-openrouter');
      refresh.mockClear();

      clickTestId('llm-action-remove');
      await settle();
      clickTestId('llm-action-remove-confirm');
      await settle();
      fixture.destroy();
      removal.resolve();
      await new Promise((resolve) => setTimeout(resolve));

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
