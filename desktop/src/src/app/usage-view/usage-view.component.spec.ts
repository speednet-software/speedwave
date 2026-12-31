import { describe, it, expect, vi } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { UsageViewComponent } from './usage-view.component';
import { ProjectStateService } from '../services/project-state.service';
import { TauriService } from '../services/tauri.service';

/**
 * Drains microtasks so the hosted LlmUsageComponent's project effect settles.
 * @param cycles - Number of ticks to drain.
 */
async function flushMicrotasks(cycles = 10): Promise<void> {
  for (let i = 0; i < cycles; i++) {
    await Promise.resolve();
  }
}

function emptySummary() {
  return { days: {}, hours: {}, totals: bucket(), skipped_lines: 0 };
}

function bucket() {
  return {
    requests: 0,
    failures: 0,
    prompt_tokens: 0,
    completion_tokens: 0,
    cache_read: 0,
    cache_write: 0,
    cost_usd: 0,
    throughput_completion_tokens: 0,
    decode_latency_ms_sum: 0,
  };
}

describe('UsageViewComponent', () => {
  async function setup(names: string[]) {
    const invoke = vi.fn().mockResolvedValue(emptySummary());
    await TestBed.configureTestingModule({
      imports: [UsageViewComponent],
      providers: [{ provide: TauriService, useValue: { invoke, listen: vi.fn() } }],
    }).compileComponents();
    TestBed.inject(ProjectStateService).projects.set(
      names.map((name) => ({ name, dir: `/tmp/${name}` }))
    );
    const fixture = TestBed.createComponent(UsageViewComponent);
    fixture.autoDetectChanges();
    await fixture.whenStable();
    await flushMicrotasks();
    return { fixture, invoke };
  }

  const el = (fixture: { nativeElement: HTMLElement }): HTMLElement => fixture.nativeElement;

  const choose = async (
    fixture: { nativeElement: HTMLElement; whenStable(): Promise<unknown> },
    value: string
  ): Promise<void> => {
    const select = el(fixture).querySelector('[data-testid="project-filter"]') as HTMLSelectElement;
    select.value = value;
    select.dispatchEvent(new Event('change'));
    await fixture.whenStable();
    await flushMicrotasks();
    await fixture.whenStable();
  };

  it('opens on All projects with a titled section per project in settings order', async () => {
    const { fixture, invoke } = await setup(['resql', 'speedwave']);

    const headings = Array.from(
      el(fixture).querySelectorAll('[data-testid="usage-project-heading"]')
    ).map((h) => [
      h.querySelector('[data-testid="project-square"]')?.textContent?.trim(),
      h.querySelector('span.mono')?.textContent?.trim(),
    ]);
    expect(el(fixture).querySelector('[data-testid="usage-title"]')?.textContent).toContain(
      'LLM usage'
    );
    expect(headings).toEqual([
      ['re', 'resql'],
      ['sp', 'speedwave'],
    ]);
    expect(el(fixture).querySelectorAll('app-llm-usage')).toHaveLength(2);
    expect(invoke).toHaveBeenCalledWith('get_llm_usage', { project: 'resql' });
    expect(invoke).toHaveBeenCalledWith('get_llm_usage', { project: 'speedwave' });
  });

  it('shows only the chosen project, without a section heading', async () => {
    const { fixture } = await setup(['resql', 'speedwave']);

    await choose(fixture, 'resql');

    expect(el(fixture).querySelector('select[data-project="resql"]')).not.toBeNull();
    expect(el(fixture).querySelectorAll('app-llm-usage')).toHaveLength(1);
    expect(el(fixture).querySelector('[data-testid="usage-project-heading"]')).toBeNull();
  });

  it('returns to every project when All projects is chosen again', async () => {
    const { fixture } = await setup(['resql', 'speedwave']);
    await choose(fixture, 'resql');

    await choose(fixture, '');

    expect(el(fixture).querySelectorAll('app-llm-usage')).toHaveLength(2);
  });

  it('says so when no project is registered and skips the dashboard', async () => {
    const { fixture, invoke } = await setup([]);

    expect(el(fixture).querySelector('[data-testid="usage-no-project"]')).not.toBeNull();
    expect(invoke).not.toHaveBeenCalledWith('get_llm_usage', expect.anything());
  });
});
