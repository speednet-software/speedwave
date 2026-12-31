import { describe, it, expect, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { By } from '@angular/platform-browser';
import { HarnessSelectorComponent } from './harness-selector.component';
import { TauriService } from '../../../services/tauri.service';
import { FeatureFlagsService } from '../../../services/feature-flags.service';
import { LlmPairsService } from '../../../services/llm-pairs.service';
import { MockTauriService } from '../../../testing/mock-tauri.service';
import { FakeFeatureFlagsService } from '../../../testing/fake-feature-flags.service';
import type { HarnessChoice } from '../../../models/llm-configuration';

const choices: HarnessChoice[] = [
  {
    slug: 'claude-code',
    name: 'Claude Code',
    experimental: false,
    models: [
      {
        model: 'opus',
        configuration_id: 'anthropic',
        configuration_name: 'Anthropic',
        unavailable: null,
      },
      {
        model: 'sonnet',
        configuration_id: 'anthropic',
        configuration_name: 'Anthropic',
        unavailable: null,
      },
    ],
    unavailable: null,
  },
  {
    slug: 'codex',
    name: 'Codex',
    experimental: true,
    models: [],
    unavailable: { reason: 'needs a ChatGPT subscription or an OpenAI key', accepts: [] },
  },
  {
    slug: 'opencode',
    name: 'OpenCode',
    experimental: true,
    models: [
      {
        model: 'gpt',
        configuration_id: 'openai',
        configuration_name: 'OpenAI',
        unavailable: { reason: 'the harness cannot start sessions yet', by_policy: false },
      },
    ],
    unavailable: null,
  },
];

describe('HarnessSelectorComponent', () => {
  let fixture: ComponentFixture<HarnessSelectorComponent>;
  let flags: FakeFeatureFlagsService;

  async function settle(): Promise<void> {
    await fixture.whenStable();
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();
  }

  function el(testid: string): HTMLElement | null {
    return fixture.debugElement.query(By.css(`[data-testid="${testid}"]`))?.nativeElement ?? null;
  }

  beforeEach(async () => {
    const tauri = new MockTauriService();
    tauri.invokeHandler = async (cmd) => (cmd === 'list_llm_pairs' ? choices : undefined);
    flags = new FakeFeatureFlagsService();
    await TestBed.configureTestingModule({
      imports: [HarnessSelectorComponent],
      providers: [
        provideRouter([]),
        { provide: TauriService, useValue: tauri },
        { provide: FeatureFlagsService, useValue: flags },
      ],
    }).compileComponents();
    await TestBed.inject(LlmPairsService).load('proj');
    fixture = TestBed.createComponent(HarnessSelectorComponent);
    fixture.componentRef.setInput('projectId', 'proj');
    fixture.componentRef.setInput('harness', 'claude-code');
  });

  it('is hidden while the experimental harnesses flag is off', async () => {
    fixture.detectChanges();
    await settle();

    expect(el('composer-harness-badge')).toBeNull();
  });

  it('shows the current harness and lists every harness when the flag is on', async () => {
    flags.setFlag('experimental_harnesses', true);
    fixture.detectChanges();
    await settle();

    expect(el('composer-harness-badge')?.textContent).toContain('Claude Code');
    el('composer-harness-badge')?.click();
    await settle();
    expect(el('harness-option-claude-code')?.textContent).toContain('2 models');
    expect(el('harness-option-codex')?.textContent).toContain('experimental');
  });

  it('disables a harness without a compatible configuration and says why', async () => {
    flags.setFlag('experimental_harnesses', true);
    fixture.detectChanges();
    await settle();
    el('composer-harness-badge')?.click();
    await settle();

    const codex = el('harness-option-codex') as HTMLButtonElement;
    expect(codex.disabled).toBe(true);
    expect(codex.textContent).toContain('needs a ChatGPT subscription or an OpenAI key');
    const link = el('harness-add-configuration-codex') as HTMLAnchorElement;
    expect(link.getAttribute('href')).toBe('/projects/proj/llm');
  });

  it('disables a harness none of whose models can start and gives the first reason', async () => {
    flags.setFlag('experimental_harnesses', true);
    const picked: string[] = [];
    fixture.componentInstance.harnessSelected.subscribe((slug) => picked.push(slug));
    fixture.detectChanges();
    await settle();
    el('composer-harness-badge')?.click();
    await settle();

    const openCode = el('harness-option-opencode') as HTMLButtonElement;
    openCode.click();

    expect(openCode.disabled).toBe(true);
    expect(openCode.textContent).toContain('the harness cannot start sessions yet');
    expect(openCode.textContent).not.toContain('1 models');
    expect(el('harness-add-configuration-opencode')).toBeNull();
    expect(picked).toEqual([]);
  });

  it('emits the slug of a harness that has configurations', async () => {
    flags.setFlag('experimental_harnesses', true);
    fixture.componentRef.setInput('harness', 'other');
    const picked: string[] = [];
    fixture.componentInstance.harnessSelected.subscribe((slug) => picked.push(slug));
    fixture.detectChanges();
    await settle();
    el('composer-harness-badge')?.click();
    await settle();

    el('harness-option-claude-code')?.click();

    expect(picked).toEqual(['claude-code']);
  });
});
