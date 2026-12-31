import { describe, it, expect } from 'vitest';
import { ConnectionStatusTracker } from './health-status.js';

describe('ConnectionStatusTracker', () => {
  it('starts in unknown state with no error', () => {
    expect(new ConnectionStatusTracker().getHealth()).toEqual({
      connection: 'unknown',
      connectionError: null,
    });
  });

  it('transitions to ok via setOk and clears prior error', () => {
    const t = new ConnectionStatusTracker();
    t.setFailed(new Error('boom'));
    t.setOk();
    expect(t.getStatus()).toBe('ok');
    expect(t.getHealth()).toEqual({ connection: 'ok', connectionError: null });
  });

  it('captures Error.message on setFailed', () => {
    const t = new ConnectionStatusTracker();
    t.setFailed(new Error('boom'));
    expect(t.getStatus()).toBe('failed');
    expect(t.getHealth()).toEqual({ connection: 'failed', connectionError: 'boom' });
  });

  it('captures String(value) when setFailed receives non-Error', () => {
    const t = new ConnectionStatusTracker();
    t.setFailed('plain-string-error');
    expect(t.getHealth().connectionError).toBe('plain-string-error');
  });
});
