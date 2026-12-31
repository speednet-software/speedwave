import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { ModelSelectorComponent, type ModelSelection } from './model-selector.component';
import { TauriService } from '../../../services/tauri.service';
import type { ModelChoice } from '../../../models/llm-configuration';
import type { ModelPickerRow } from '../../../models/model-picker';
import { makeChatPair } from '../../../testing/chat-pair';

describe('ModelSelectorComponent with configurations', () => {
  let fixture: ComponentFixture<ModelSelectorComponent>;
  let discoveryFails: boolean;

  const localPair = makeChatPair('local', { model: 'qwen' }, { name: 'Local server' });
  const subscriptionPair = makeChatPair(
    'anthropic_oauth',
    { model: 'claude-opus-5-5' },
    { name: 'Anthropic subscription' }
  );
  let invoke: ReturnType<typeof vi.fn>;

  const others: ModelChoice[] = [
    {
      model: 'opus',
      configuration_id: 'anthropic',
      configuration_name: 'Anthropic subscription',
      unavailable: null,
    },
    {
      model: null,
      configuration_id: 'anthropic',
      configuration_name: 'Anthropic subscription',
      unavailable: null,
    },
  ];

  async function settle(): Promise<void> {
    await fixture.whenStable();
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();
  }

  function text(testid: string): string {
    return (
      fixture.debugElement.query(By.css(`[data-testid="${testid}"]`))?.nativeElement.textContent ??
      ''
    );
  }

  beforeEach(async () => {
    discoveryFails = false;
    invoke = vi.fn(async (cmd: string) => {
      if (cmd === 'get_active_provider_summary') return { effort_levels: ['low', 'high'] };
      if (cmd === 'get_effort_pin') return null;
      if (cmd === 'get_model_pin') return null;
      if (cmd === 'get_chat_session_info') return { state: 'unavailable' };
      if (cmd === 'discover_llm_models') {
        if (discoveryFails) throw new Error('offline');
        return { models: [{ id: 'qwen' }, { id: 'llama' }] };
      }
      if (cmd === 'list_anthropic_models') return [];
      if (cmd === 'list_model_picker') return { rows: [pickerRow('claude-opus-5-5')] };
      throw new Error(`unexpected invoke: ${cmd}`);
    });
    await TestBed.configureTestingModule({
      imports: [ModelSelectorComponent],
      providers: [{ provide: TauriService, useValue: { invoke } }],
    }).compileComponents();
    fixture = TestBed.createComponent(ModelSelectorComponent);
    fixture.componentRef.setInput('projectId', 'proj');
    fixture.componentRef.setInput('tabId', 'tab-1');
    fixture.componentRef.setInput('pair', localPair);
    fixture.componentRef.setInput('otherChoices', others);
    fixture.detectChanges();
    await settle();
  });

  function pickerRow(id: string): ModelPickerRow {
    return {
      id,
      wire_id: `${id}[1m]`,
      is_default: true,
      display_name: null,
      description: null,
      requires_usage_credits: false,
      effort_levels: ['high'],
      default_effort: 'high',
    };
  }

  function openList(): Promise<void> {
    fixture.debugElement
      .query(By.css('[data-testid="composer-model-badge"]'))
      .nativeElement.click();
    return settle();
  }

  function optionIds(): string[] {
    return fixture.debugElement
      .queryAll(By.css('[data-testid^="model-selector-option-"]'))
      .map((option) => option.nativeElement.getAttribute('data-testid') as string);
  }

  it('asks the server of the configuration with the key stored in the project', async () => {
    await openList();

    expect(invoke).toHaveBeenCalledWith('discover_llm_models', {
      args: { provider: 'local', baseUrl: 'http://host.docker.internal:4000', project: 'proj' },
    });
  });

  it('emits a routed pick with the harness and the configuration of the tab', async () => {
    const picks: ModelSelection[] = [];
    fixture.componentInstance.modelSelected.subscribe((pick) => picks.push(pick));
    await openList();
    fixture.debugElement
      .query(By.css('[data-testid="model-selector-option-llama"]'))
      .nativeElement.click();

    expect(picks).toEqual([
      {
        catalogId: 'llama',
        wireId: 'local/llama',
        harness: 'claude-code',
        providerId: 'local',
        kind: 'local',
        isDefault: false,
        contextTokens: null,
      },
    ]);
  });

  it('shows the rows, the stops and the name of the next pair in an open list', async () => {
    await openList();
    expect(optionIds()).toEqual(['model-selector-option-qwen', 'model-selector-option-llama']);

    fixture.componentRef.setInput('tabId', 'tab-2');
    fixture.componentRef.setInput('pair', subscriptionPair);
    fixture.detectChanges();
    await settle();

    expect(optionIds()).toEqual(['model-selector-option-claude-opus-5-5']);
    expect(text('composer-model-badge')).toContain('Anthropic subscription');
    expect(invoke).toHaveBeenCalledWith('list_model_picker', { project: 'proj', tabId: 'tab-2' });
    expect(invoke).toHaveBeenCalledWith('get_chat_session_info', {
      project: 'proj',
      tabId: 'tab-2',
    });

    fixture.componentRef.setInput('tabId', 'tab-1');
    fixture.componentRef.setInput('pair', localPair);
    fixture.detectChanges();
    await settle();
    expect(optionIds()).toEqual(['model-selector-option-qwen', 'model-selector-option-llama']);
  });

  it('shows no rows and no effort before the pair of the tab is known', async () => {
    fixture.componentRef.setInput('pair', null);
    fixture.detectChanges();
    await openList();

    expect(optionIds()).toEqual([]);
    expect(fixture.debugElement.query(By.css('[data-testid="effort-segment"]'))).toBeNull();
  });

  it('shows the configuration name next to the model in the badge', () => {
    expect(text('composer-model-badge')).toContain('Local server');
  });

  it("names the configuration next to each model of the tab's configuration", async () => {
    fixture.debugElement
      .query(By.css('[data-testid="composer-model-badge"]'))
      .nativeElement.click();
    await settle();

    expect(text('model-selector-option-qwen')).toContain('Local server');
  });

  it('lists the models of other configurations with their configuration name and emits the pick', async () => {
    const picked: ModelChoice[] = [];
    fixture.componentInstance.pairSelected.subscribe((choice) => picked.push(choice));
    fixture.debugElement
      .query(By.css('[data-testid="composer-model-badge"]'))
      .nativeElement.click();
    await settle();

    const row = fixture.debugElement.query(
      By.css('[data-testid="model-selector-pair-anthropic-opus"]')
    );
    expect(row.nativeElement.textContent).toContain('Anthropic subscription');
    row.nativeElement.click();

    expect(picked).toEqual([others[0]]);
  });

  function row(testid: string): HTMLButtonElement {
    return fixture.debugElement.query(By.css(`[data-testid="${testid}"]`)).nativeElement;
  }

  it('shows an unavailable model of another configuration disabled with its reason and ignores a click on it', async () => {
    const reason = 'a session starts on it only while it is the default configuration';
    const picked: ModelChoice[] = [];
    fixture.componentInstance.pairSelected.subscribe((choice) => picked.push(choice));
    fixture.componentRef.setInput('otherChoices', [
      { ...others[0], unavailable: { reason, by_policy: false } },
      others[1],
    ]);
    await openList();

    const blocked = row('model-selector-pair-anthropic-opus');
    blocked.click();

    expect(blocked.disabled).toBe(true);
    expect(blocked.textContent).toContain(reason);
    expect(picked).toEqual([]);
    expect(row('model-selector-pair-anthropic-').disabled).toBe(false);
  });

  it("shows an unavailable model of the tab's configuration disabled with its reason and leaves the others", async () => {
    const reason = "the policy of your organization sets the model of this project to 'llama'";
    const own = { configuration_id: 'local', configuration_name: 'Local server' };
    const picked: unknown[] = [];
    fixture.componentInstance.modelSelected.subscribe((selection) => picked.push(selection));
    fixture.componentRef.setInput('ownChoices', [
      { ...own, model: 'qwen', unavailable: { reason, by_policy: true } },
      { ...own, model: 'llama', unavailable: null },
    ]);
    await openList();

    const blocked = row('model-selector-option-qwen');
    blocked.click();

    expect(blocked.disabled).toBe(true);
    expect(blocked.textContent).toContain(reason);
    expect(picked).toEqual([]);
    expect(row('model-selector-option-llama').disabled).toBe(false);
  });

  it("disables a model the project does not list when the tab's whole configuration is unavailable", async () => {
    const reason = 'the LLM proxy is turned off for this project';
    fixture.componentRef.setInput('ownChoices', [
      {
        model: 'qwen',
        configuration_id: 'local',
        configuration_name: 'Local server',
        unavailable: { reason, by_policy: false },
      },
    ]);
    await openList();

    expect(row('model-selector-option-llama').disabled).toBe(true);
    expect(text('model-selector-option-llama')).toContain(reason);
  });

  it("still lists the other configurations when the models of the tab's configuration fail to load", async () => {
    discoveryFails = true;
    fixture.debugElement
      .query(By.css('[data-testid="composer-model-badge"]'))
      .nativeElement.click();
    await settle();

    expect(text('model-selector-error')).not.toBe('');
    expect(text('model-selector-pair-anthropic-opus')).toContain('Anthropic subscription');
  });

  it('shows no other-configuration section when the harness has one configuration', async () => {
    fixture.componentRef.setInput('otherChoices', []);
    fixture.debugElement
      .query(By.css('[data-testid="composer-model-badge"]'))
      .nativeElement.click();
    await settle();

    expect(fixture.debugElement.query(By.css('[data-testid="model-selector-other"]'))).toBeNull();
  });
});
