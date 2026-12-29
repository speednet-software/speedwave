import { describe, it, expect, beforeEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { HarnessService } from './harness.service';
import { TauriService } from './tauri.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import type { HarnessCapabilities, HarnessInfo } from '../models/harness';

const ALL: HarnessCapabilities = {
  control_channel: true,
  resume_from_message: true,
  subagents: true,
  workflow: true,
  user_questions: true,
  plan_limits: true,
  ide: true,
  statusline: true,
  slash_commands: true,
};

describe('HarnessService', () => {
  let mockTauri: MockTauriService;

  function create(info: HarnessInfo | Error | undefined): HarnessService {
    mockTauri.invokeHandler = async (cmd) => {
      if (cmd !== 'get_harness_info') return undefined;
      if (info instanceof Error) throw info;
      return info;
    };
    return TestBed.inject(HarnessService);
  }

  async function settle(): Promise<void> {
    for (let i = 0; i < 3; i++) await new Promise((r) => setTimeout(r, 0));
  }

  beforeEach(() => {
    mockTauri = new MockTauriService();
    TestBed.configureTestingModule({
      providers: [{ provide: TauriService, useValue: mockTauri }],
    });
  });

  it('names the harness as the manifest does', async () => {
    const service = create({ name: 'Codex', capabilities: ALL });
    await settle();

    expect(service.name()).toBe('Codex');
  });

  it('reports what the manifest declares and hides what it leaves out', async () => {
    const service = create({
      name: 'Codex',
      capabilities: { ...ALL, plan_limits: false, control_channel: false },
    });
    await settle();

    expect(service.reports('plan_limits')).toBe(false);
    expect(service.reports('control_channel')).toBe(false);
    expect(service.reports('subagents')).toBe(true);
  });

  it('keeps elements in place and names the harness neutrally until the backend answers', () => {
    const service = create(undefined);

    expect(service.reports('plan_limits')).toBe(true);
    expect(service.name()).toBe('the agent');
  });

  it('keeps the neutral name when the backend fails', async () => {
    const service = create(new Error('no backend'));
    await settle();

    expect(service.name()).toBe('the agent');
    expect(service.reports('plan_limits')).toBe(true);
  });
});
