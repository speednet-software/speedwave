import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { ModelSelectorComponent } from './model-selector.component';
import { TauriService } from '../../../services/tauri.service';
import type { ModelChoice } from '../../../models/llm-configuration';

describe('ModelSelectorComponent with configurations', () => {
  let fixture: ComponentFixture<ModelSelectorComponent>;

  const summary = {
    provider_id: 'local',
    kind: 'local',
    model: 'qwen',
    base_url: 'http://host.docker.internal:4000',
    effort_levels: ['low', 'high'],
  };

  const others: ModelChoice[] = [
    { model: 'opus', configuration_id: 'anthropic', configuration_name: 'Anthropic subscription' },
    { model: null, configuration_id: 'anthropic', configuration_name: 'Anthropic subscription' },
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
    const invoke = vi.fn(async (cmd: string) => {
      if (cmd === 'get_active_provider_summary') return summary;
      if (cmd === 'get_effort_pin') return null;
      if (cmd === 'get_model_pin') return null;
      if (cmd === 'get_chat_session_info') return { state: 'unavailable' };
      if (cmd === 'discover_llm_models') return { models: [{ id: 'qwen' }] };
      if (cmd === 'list_anthropic_models') return [];
      if (cmd === 'list_model_picker') return null;
      throw new Error(`unexpected invoke: ${cmd}`);
    });
    await TestBed.configureTestingModule({
      imports: [ModelSelectorComponent],
      providers: [{ provide: TauriService, useValue: { invoke } }],
    }).compileComponents();
    fixture = TestBed.createComponent(ModelSelectorComponent);
    fixture.componentRef.setInput('projectId', 'proj');
    fixture.componentRef.setInput('configurationName', 'Local server');
    fixture.componentRef.setInput('otherChoices', others);
    fixture.detectChanges();
    await settle();
  });

  it('shows the configuration name next to the model in the badge', () => {
    expect(text('composer-model-badge')).toContain('Local server');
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

  it('shows no other-configuration section when the harness has one configuration', async () => {
    fixture.componentRef.setInput('otherChoices', []);
    fixture.debugElement
      .query(By.css('[data-testid="composer-model-badge"]'))
      .nativeElement.click();
    await settle();

    expect(fixture.debugElement.query(By.css('[data-testid="model-selector-other"]'))).toBeNull();
  });
});
