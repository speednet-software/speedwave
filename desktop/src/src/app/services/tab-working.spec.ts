import { describe, it, expect } from 'vitest';
import { isTabWorking } from './tab-working';
import type { AgentView } from '../chat/agents/agents';

function agent(status: AgentView['status']): AgentView {
  return {
    id: 'a1',
    label: 'Watch',
    type: null,
    background: true,
    status,
    toolCount: 0,
    lastActivity: '',
    result: null,
  };
}

describe('isTabWorking', () => {
  it('is false with no response in progress and no agents', () => {
    expect(isTabWorking(false, [])).toBe(false);
  });

  it('is true while a response is in progress, including one waiting for an answer', () => {
    expect(isTabWorking(true, [])).toBe(true);
  });

  it('is true while a background agent runs after the turn ended', () => {
    expect(isTabWorking(false, [agent('completed'), agent('running')])).toBe(true);
  });

  it('is false when every agent has finished', () => {
    expect(isTabWorking(false, [agent('completed'), agent('error')])).toBe(false);
  });
});
