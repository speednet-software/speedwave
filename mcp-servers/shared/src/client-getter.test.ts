import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createClientGetter, clientIfConfigured, NotConfiguredError } from './client-getter.js';
import { notConfiguredMessage } from './errors.js';

describe('createClientGetter', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;
  const makeClient = vi.fn((values: Readonly<Record<string, string>>) => ({ ...values }));
  const getter = () =>
    createClientGetter({
      displayName: 'Test',
      fields: { required: ['token'], optional: ['host_url'] },
      makeClient,
    });

  beforeEach(() => {
    makeClient.mockClear();
    dir = mkdtempSync(join(tmpdir(), 'client-getter-'));
    process.env.TOKENS_DIR = dir;
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
    if (savedTokensDir === undefined) {
      delete process.env.TOKENS_DIR;
    } else {
      process.env.TOKENS_DIR = savedTokensDir;
    }
  });

  it('builds the client from the current files', async () => {
    writeFileSync(join(dir, 'token'), 'abc');
    const client = await getter()();
    expect(client).toEqual({ token: 'abc' });
  });

  it('reuses the client while the content is unchanged', async () => {
    writeFileSync(join(dir, 'token'), 'abc');
    const getClient = getter();
    const first = await getClient();
    const second = await getClient();
    expect(second).toBe(first);
    expect(makeClient).toHaveBeenCalledTimes(1);
  });

  it('builds a new client when a required value changes', async () => {
    writeFileSync(join(dir, 'token'), 'abc');
    const getClient = getter();
    const first = await getClient();
    writeFileSync(join(dir, 'token'), 'def');
    const second = await getClient();
    expect(second).not.toBe(first);
    expect(second).toEqual({ token: 'def' });
  });

  it('builds a new client when an optional value appears', async () => {
    writeFileSync(join(dir, 'token'), 'abc');
    const getClient = getter();
    await getClient();
    writeFileSync(join(dir, 'host_url'), 'https://example.test');
    const second = await getClient();
    expect(second).toEqual({ token: 'abc', host_url: 'https://example.test' });
  });

  it('throws NotConfiguredError with the teaching message when a required file is missing', async () => {
    const error = await getter()().catch((e: unknown) => e);
    expect(error).toBeInstanceOf(NotConfiguredError);
    expect((error as Error).message).toBe(notConfiguredMessage('Test'));
    expect(makeClient).not.toHaveBeenCalled();
  });

  it('starts working once the file appears', async () => {
    const getClient = getter();
    await expect(getClient()).rejects.toBeInstanceOf(NotConfiguredError);
    writeFileSync(join(dir, 'token'), 'abc');
    await expect(getClient()).resolves.toEqual({ token: 'abc' });
  });

  it('throws NotConfiguredError after the file is removed', async () => {
    writeFileSync(join(dir, 'token'), 'abc');
    const getClient = getter();
    await getClient();
    rmSync(join(dir, 'token'));
    await expect(getClient()).rejects.toBeInstanceOf(NotConfiguredError);
  });

  it('builds a fresh client when the same value returns after a removal', async () => {
    writeFileSync(join(dir, 'token'), 'abc');
    const getClient = getter();
    const first = await getClient();
    rmSync(join(dir, 'token'));
    await getClient().catch(() => undefined);
    writeFileSync(join(dir, 'token'), 'abc');
    const second = await getClient();
    expect(second).not.toBe(first);
  });
});

describe('clientIfConfigured', () => {
  it('returns the client the getter returned', async () => {
    expect(await clientIfConfigured(async () => 'client')).toBe('client');
  });

  it('returns undefined when the getter says not configured', async () => {
    const getClient = async () => {
      throw new NotConfiguredError('Test');
    };
    expect(await clientIfConfigured(getClient)).toBeUndefined();
  });

  it('rethrows any other error', async () => {
    const getClient = async () => {
      throw new Error('unreadable');
    };
    await expect(clientIfConfigured(getClient)).rejects.toThrow('unreadable');
  });
});
