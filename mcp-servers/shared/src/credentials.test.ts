import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readCredentials } from './credentials.js';

describe('readCredentials', () => {
  let dir: string;
  const savedTokensDir = process.env.TOKENS_DIR;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'credentials-'));
    process.env.TOKENS_DIR = dir;
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
    if (savedTokensDir === undefined) {
      delete process.env.TOKENS_DIR;
    } else {
      process.env.TOKENS_DIR = savedTokensDir;
    }
    vi.restoreAllMocks();
  });

  it('returns trimmed required and optional values when the files exist', async () => {
    writeFileSync(join(dir, 'token'), 'abc\n');
    writeFileSync(join(dir, 'host_url'), 'https://example.test\n');
    const result = await readCredentials({ required: ['token'], optional: ['host_url'] });
    expect(result).toEqual({
      configured: true,
      values: { token: 'abc', host_url: 'https://example.test' },
    });
  });

  it('omits an optional field whose file is missing or empty', async () => {
    writeFileSync(join(dir, 'token'), 'abc');
    writeFileSync(join(dir, 'empty'), '\n');
    const result = await readCredentials({
      required: ['token'],
      optional: ['host_url', 'empty'],
    });
    expect(result).toEqual({ configured: true, values: { token: 'abc' } });
  });

  it('names every required field whose file is missing or empty', async () => {
    writeFileSync(join(dir, 'b'), '  \n');
    const result = await readCredentials({ required: ['a', 'b', 'c'] });
    expect(result).toEqual({ configured: false, missing: ['a', 'b', 'c'] });
  });

  it('is configured with no required fields and no files', async () => {
    const result = await readCredentials({ required: [], optional: ['api_key'] });
    expect(result).toEqual({ configured: true, values: {} });
  });

  it('reads the current content on every call', async () => {
    writeFileSync(join(dir, 'token'), 'first');
    const first = await readCredentials({ required: ['token'] });
    writeFileSync(join(dir, 'token'), 'second');
    const second = await readCredentials({ required: ['token'] });
    rmSync(join(dir, 'token'));
    const third = await readCredentials({ required: ['token'] });
    expect(first).toEqual({ configured: true, values: { token: 'first' } });
    expect(second).toEqual({ configured: true, values: { token: 'second' } });
    expect(third).toEqual({ configured: false, missing: ['token'] });
  });

  it('follows TOKENS_DIR at call time', async () => {
    const other = mkdtempSync(join(tmpdir(), 'credentials-other-'));
    writeFileSync(join(other, 'token'), 'elsewhere');
    process.env.TOKENS_DIR = other;
    const result = await readCredentials({ required: ['token'] });
    rmSync(other, { recursive: true, force: true });
    expect(result).toEqual({ configured: true, values: { token: 'elsewhere' } });
  });

  it('throws a read error for a read error on a required field', async () => {
    mkdirSync(join(dir, 'token'));
    await expect(readCredentials({ required: ['token'] })).rejects.toMatchObject({
      name: 'CredentialsReadError',
      message: "Cannot read the credential file 'token'",
    });
  });

  it('throws a read error for a read error on an optional field', async () => {
    mkdirSync(join(dir, 'host_url'));
    await expect(readCredentials({ required: [], optional: ['host_url'] })).rejects.toMatchObject({
      name: 'CredentialsReadError',
      message: "Cannot read the credential file 'host_url'",
    });
  });

  it('names the field and not the directory in the read error', async () => {
    mkdirSync(join(dir, 'token'));
    const error = await readCredentials({ required: ['token'] }).catch((e: unknown) => e);
    expect((error as Error).message).toContain("'token'");
    expect((error as Error).message).not.toContain(dir);
  });

  it('never logs values', async () => {
    const spies = [
      vi.spyOn(console, 'log').mockImplementation(() => {}),
      vi.spyOn(console, 'warn').mockImplementation(() => {}),
      vi.spyOn(console, 'error').mockImplementation(() => {}),
    ];
    writeFileSync(join(dir, 'token'), 'super-secret-value');
    await readCredentials({ required: ['token'] });
    expect(
      spies
        .flatMap((s) => s.mock.calls)
        .flat()
        .join(' ')
    ).not.toContain('super-secret-value');
  });
});
