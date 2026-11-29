import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { mkdtempSync, writeFileSync, mkdirSync, rmSync } from 'fs';
import { join } from 'path';
import { tmpdir } from 'os';

vi.mock('./service-list.js', () => ({
  getAllServiceNames: () => ['slack', 'gitlab'],
}));

let secretsDir: string;

vi.mock('fs', async (importOriginal) => {
  const actual = (await importOriginal()) as typeof import('fs');
  return {
    ...actual,
    existsSync: (path: string) => {
      if (typeof path === 'string' && path.startsWith('/secrets/')) {
        const filename = path.replace('/secrets/', '');
        return actual.existsSync(join(secretsDir, filename));
      }
      return actual.existsSync(path);
    },
    readFileSync: (path: string, encoding: string) => {
      if (typeof path === 'string' && path.startsWith('/secrets/')) {
        const filename = path.replace('/secrets/', '');
        return actual.readFileSync(join(secretsDir, filename), encoding);
      }
      return actual.readFileSync(path, encoding);
    },
  };
});

import { getAuthToken } from './auth-tokens.js';

describe('auth-tokens', () => {
  beforeEach(() => {
    secretsDir = mkdtempSync(join(tmpdir(), 'auth-tokens-test-'));
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('reads the token from the file and trims whitespace', () => {
    writeFileSync(join(secretsDir, 'slack-auth-token'), '  my-secret-token  \n');

    expect(getAuthToken('slack')).toBe('my-secret-token');
  });

  it('returns undefined for an empty token file', () => {
    writeFileSync(join(secretsDir, 'slack-auth-token'), '   \n');

    expect(getAuthToken('slack')).toBeUndefined();
  });

  it('returns undefined for a service with no token file', () => {
    expect(getAuthToken('slack')).toBeUndefined();
  });

  it('reads each service from its own file', () => {
    writeFileSync(join(secretsDir, 'slack-auth-token'), 'slack-token');
    writeFileSync(join(secretsDir, 'gitlab-auth-token'), 'gitlab-token');

    expect(getAuthToken('slack')).toBe('slack-token');
    expect(getAuthToken('gitlab')).toBe('gitlab-token');
  });

  it('returns the new value when the file changes between two calls', () => {
    writeFileSync(join(secretsDir, 'slack-auth-token'), 'first');
    expect(getAuthToken('slack')).toBe('first');

    writeFileSync(join(secretsDir, 'slack-auth-token'), 'second\n');
    expect(getAuthToken('slack')).toBe('second');
  });

  it('returns undefined once the file is removed', () => {
    writeFileSync(join(secretsDir, 'slack-auth-token'), 'token');
    expect(getAuthToken('slack')).toBe('token');

    rmSync(join(secretsDir, 'slack-auth-token'));
    expect(getAuthToken('slack')).toBeUndefined();
  });

  it('returns undefined and warns when the file cannot be read', () => {
    mkdirSync(join(secretsDir, 'slack-auth-token'));
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});

    expect(getAuthToken('slack')).toBeUndefined();
    const warnMessages = warnSpy.mock.calls.map((c) => c.join(' '));
    expect(warnMessages.some((msg) => msg.includes('Could not read token for slack'))).toBe(true);
  });

  it('ignores a service that is not in getAllServiceNames', () => {
    writeFileSync(join(secretsDir, 'redmine-auth-token'), 'redmine-token');

    expect(getAuthToken('redmine')).toBeUndefined();
  });
});
