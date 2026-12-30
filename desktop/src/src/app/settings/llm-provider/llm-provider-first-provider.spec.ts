import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { LlmProviderComponent } from './llm-provider.component';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
import { LoggerService } from '../../services/logger.service';
import { AnthropicModelsService } from '../../services/anthropic-models.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { makeMockLogger } from '../../testing/mock-logger';

interface Backend {
  providerSaved: boolean;
  applied: boolean;
  signedIn: boolean;
  keySaved: boolean;
}

function install(mockTauri: MockTauriService, backend: Backend): void {
  mockTauri.invokeHandler = async (cmd: string) => {
    switch (cmd) {
      case 'get_llm_config':
        return { provider: 'anthropic', model: null, base_url: null, default_base_url: null };
      case 'list_anthropic_models':
        return [];
      case 'discover_llm_models':
        return { models: [{ id: 'openai/gpt-5' }] };
      case 'update_llm_config':
        backend.providerSaved = true;
        return undefined;
      case 'set_llm_provider_key':
        return null;
      case 'save_api_key':
        backend.providerSaved = true;
        backend.keySaved = true;
        return { restage_error: null };
      case 'get_auth_status':
        return {
          status: backend.providerSaved ? 'ready' : 'no_provider',
          api_key_configured: backend.keySaved,
          oauth_authenticated: backend.signedIn,
          oauth_sign_in: backend.signedIn ? 'verified' : 'none',
          needs_anthropic_auth: true,
          provider_configured: backend.providerSaved,
        };
      case 'get_pending_changes':
        return {
          plan: {
            id: 'plan',
            stack_running: true,
            note: null,
            services: [],
            changes: [],
            provider_pending: backend.providerSaved && !backend.applied,
          },
          last_apply_error: null,
        };
      case 'apply_pending_changes':
        backend.applied = true;
        return { status: 'applied', applied: ['claude', 'proxy'], note: null };
      default:
        return undefined;
    }
  };
}

describe('LlmProviderComponent first provider of a project', () => {
  let component: LlmProviderComponent;
  let fixture: ComponentFixture<LlmProviderComponent>;
  let projectState: ProjectStateService;
  let backend: Backend;

  beforeEach(async () => {
    const mockTauri = new MockTauriService();
    backend = { providerSaved: false, applied: false, signedIn: false, keySaved: false };
    install(mockTauri, backend);
    await TestBed.configureTestingModule({
      imports: [LlmProviderComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: makeMockLogger() },
      ],
    }).compileComponents();
    TestBed.inject(AnthropicModelsService).resetForTesting();
    projectState = TestBed.inject(ProjectStateService);
    projectState.bootProject.set('proj');
    projectState.setStatus('proj', 'no_provider');
    fixture = TestBed.createComponent(LlmProviderComponent);
    component = fixture.componentInstance;
    fixture.componentRef.setInput('activeProject', 'proj');
  });

  afterEach(() => {
    fixture.destroy();
  });

  async function applyFromTheBar(): Promise<void> {
    await projectState.applyChanges('proj', 'plan', true);
  }

  it('waits for Apply after OpenRouter is saved, then opens the chat', async () => {
    const row = component.extraProviders().find((r) => r.id === 'openrouter');
    component.onExtraKeyInput(row!, 'sk-or-test');
    row!.model = 'openai/gpt-5';
    component.selectExtraProvider(row!);

    await component.saveConfig();
    await flushMicrotasks();

    expect(projectState.status()).toBe('apply_required');

    await applyFromTheBar();

    expect(projectState.status()).toBe('ready');
  });

  it('waits for Apply after an Anthropic API key is saved, then opens the chat', async () => {
    component.anthropicApiKeyInput.set('sk-ant-test');

    await component.saveAnthropicApiKey();
    await flushMicrotasks();

    expect(projectState.status()).toBe('apply_required');

    await applyFromTheBar();

    expect(projectState.status()).toBe('ready');
  });

  it('waits for Apply after the Anthropic sign-in is saved, then opens the chat', async () => {
    backend.signedIn = true;

    await component.onOAuthDone(true);
    await flushMicrotasks();

    expect(projectState.status()).toBe('apply_required');

    await applyFromTheBar();

    expect(projectState.status()).toBe('ready');
  });
});

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 20; i++) await Promise.resolve();
}
