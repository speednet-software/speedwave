import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

const startMock = vi.fn(async () => 4321);
const createMCPServerMock = vi.fn(() => ({ start: startMock }));
vi.mock('./server.js', () => ({
  createMCPServer: (opts: unknown) => createMCPServerMock(opts),
}));

vi.mock('./retry.js', () => ({
  retryAsync: (fn: () => Promise<unknown>) => fn(),
}));

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { bootWorker } from './boot.js';
import { NotConfiguredError } from './client-getter.js';
import { notConfiguredMessage } from './errors.js';

describe('bootWorker', () => {
  let exitSpy: ReturnType<typeof vi.spyOn>;
  let stdoutSpy: ReturnType<typeof vi.spyOn>;
  let logSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;
  let errorSpy: ReturnType<typeof vi.spyOn>;
  const savedEnv = { ...process.env };

  beforeEach(() => {
    createMCPServerMock.mockClear();
    startMock.mockClear();
    exitSpy = vi.spyOn(process, 'exit').mockImplementation(((code?: number) => {
      throw new Error(`exit:${code}`);
    }) as never);
    stdoutSpy = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    logSpy = vi.spyOn(console, 'log').mockImplementation(() => {});
    warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
    errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
  });

  afterEach(() => {
    vi.restoreAllMocks();
    process.env = { ...savedEnv };
  });

  it('boots a configured worker: auth gate passes, tools + health wired, port announced', async () => {
    process.env.PORT = '3000';
    process.env.MCP_TEST_AUTH_TOKEN = 'secret';
    const makeTools = vi.fn(() => []);
    const makeHealthCheck = vi.fn(() => async () => {});

    const port = await bootWorker({
      serverName: 'mcp-test',
      version: '1.0.0',
      displayName: 'Test',
      authTokenEnv: 'MCP_TEST_AUTH_TOKEN',
      host: '0.0.0.0',
      initClient: async () => ({ ok: true }),
      makeTools,
      makeHealthCheck,
    });

    expect(port).toBe(4321);
    const opts = createMCPServerMock.mock.calls[0][0] as Record<string, unknown>;
    expect(opts.name).toBe('mcp-test');
    expect(opts.port).toBe(3000);
    expect(opts.host).toBe('0.0.0.0');
    expect(opts.auth).toEqual({ token: 'secret' });
    expect(makeTools).toHaveBeenCalledWith({ ok: true });
    expect(makeHealthCheck).toHaveBeenCalledWith({ ok: true }, true);
    expect(stdoutSpy).toHaveBeenCalledWith(JSON.stringify({ port: 4321 }) + '\n');
  });

  it('exits when the required auth token env var is missing', async () => {
    delete process.env.MCP_TEST_AUTH_TOKEN;
    await expect(
      bootWorker({
        serverName: 'mcp-test',
        version: '1.0.0',
        authTokenEnv: 'MCP_TEST_AUTH_TOKEN',
        makeTools: () => [],
      })
    ).rejects.toThrow('exit:1');
    expect(errorSpy.mock.calls.flat().join(' ')).toContain('MCP_TEST_AUTH_TOKEN is required');
  });

  describe('auth token source', () => {
    let dir: string;
    const boot = () =>
      bootWorker({
        serverName: 'mcp-test',
        version: '1.0.0',
        authTokenEnv: 'MCP_TEST_AUTH_TOKEN',
        makeTools: () => [],
      });
    const servedToken = () =>
      (createMCPServerMock.mock.calls[0][0] as { auth: { token: string } }).auth.token;

    beforeEach(() => {
      dir = mkdtempSync(join(tmpdir(), 'boot-token-'));
      delete process.env.MCP_TEST_AUTH_TOKEN;
      delete process.env.MCP_TEST_AUTH_TOKEN_FILE;
    });

    afterEach(() => {
      rmSync(dir, { recursive: true, force: true });
    });

    it('uses the trimmed file content and prefers it over the env value', async () => {
      const file = join(dir, 'token');
      writeFileSync(file, 'from-file\n');
      process.env.MCP_TEST_AUTH_TOKEN_FILE = file;
      process.env.MCP_TEST_AUTH_TOKEN = 'from-env';
      await boot();
      expect(servedToken()).toBe('from-file');
    });

    it('uses the env value when no file is configured', async () => {
      process.env.MCP_TEST_AUTH_TOKEN = 'from-env';
      await boot();
      expect(servedToken()).toBe('from-env');
    });

    it('falls back to the env value when the file is empty', async () => {
      const file = join(dir, 'token');
      writeFileSync(file, '\n');
      process.env.MCP_TEST_AUTH_TOKEN_FILE = file;
      process.env.MCP_TEST_AUTH_TOKEN = 'from-env';
      await boot();
      expect(servedToken()).toBe('from-env');
    });

    it('falls back to the env value when the file is unreadable', async () => {
      process.env.MCP_TEST_AUTH_TOKEN_FILE = join(dir, 'missing');
      process.env.MCP_TEST_AUTH_TOKEN = 'from-env';
      await boot();
      expect(servedToken()).toBe('from-env');
      const warned = warnSpy.mock.calls.flat().join(' ');
      expect(warned).toContain('MCP_TEST_AUTH_TOKEN_FILE');
      expect(warned).not.toContain(join(dir, 'missing'));
    });

    it('exits when the file is empty and no env value exists', async () => {
      const file = join(dir, 'token');
      writeFileSync(file, '');
      process.env.MCP_TEST_AUTH_TOKEN_FILE = file;
      await expect(boot()).rejects.toThrow('exit:1');
    });

    it('exits when the file is missing and no env value exists', async () => {
      process.env.MCP_TEST_AUTH_TOKEN_FILE = join(dir, 'missing');
      await expect(boot()).rejects.toThrow('exit:1');
      expect(errorSpy.mock.calls.flat().join(' ')).toContain('MCP_TEST_AUTH_TOKEN is required');
    });
  });

  it('exits on an invalid PORT value', async () => {
    process.env.PORT = 'not-a-port';
    await expect(
      bootWorker({ serverName: 'mcp-test', version: '1.0.0', makeTools: () => [] })
    ).rejects.toThrow('exit:1');
  });

  it('exits on an out-of-range PORT value', async () => {
    process.env.PORT = '70000';
    await expect(
      bootWorker({ serverName: 'mcp-test', version: '1.0.0', makeTools: () => [] })
    ).rejects.toThrow('exit:1');
  });

  it('defaults displayName to serverName in the not-configured warning', async () => {
    await bootWorker({
      serverName: 'mcp-thing',
      version: '1.0.0',
      initClient: async () => null,
      makeTools: () => [],
    });
    expect(warnSpy.mock.calls.flat().join(' ')).toContain('mcp-thing not configured');
  });

  it('logs client-initialized when init returns a configured client without health check', async () => {
    await bootWorker({
      serverName: 'mcp-test',
      version: '1.0.0',
      displayName: 'Test',
      initClient: async () => ({ ok: true }),
      makeTools: () => [],
    });
    expect(logSpy.mock.calls.flat().join(' ')).toContain('Test client initialized');
  });

  it('defaults the port to 3000 when PORT is unset', async () => {
    delete process.env.PORT;
    await bootWorker({ serverName: 'mcp-test', version: '1.0.0', makeTools: () => [] });
    const opts = createMCPServerMock.mock.calls[0][0] as Record<string, unknown>;
    expect(opts.port).toBe(3000);
  });

  it('honours defaultPort (os/host-side use "0")', async () => {
    delete process.env.PORT;
    await bootWorker({
      serverName: 'mcp-os',
      version: '1.0.0',
      defaultPort: '0',
      makeTools: () => [],
    });
    const opts = createMCPServerMock.mock.calls[0][0] as Record<string, unknown>;
    expect(opts.port).toBe(0);
  });

  it('omits host (host-side default) when host is not provided', async () => {
    await bootWorker({ serverName: 'mcp-os', version: '1.0.0', makeTools: () => [] });
    const opts = createMCPServerMock.mock.calls[0][0] as Record<string, unknown>;
    expect('host' in opts).toBe(false);
  });

  it('omits auth when no authTokenEnv is given', async () => {
    await bootWorker({ serverName: 'mcp-test', version: '1.0.0', makeTools: () => [] });
    const opts = createMCPServerMock.mock.calls[0][0] as Record<string, unknown>;
    expect('auth' in opts).toBe(false);
  });

  it('warns (and continues) when client init returns null and policy is warn', async () => {
    const makeTools = vi.fn(() => []);
    await bootWorker({
      serverName: 'mcp-test',
      version: '1.0.0',
      displayName: 'Test',
      initClient: async () => null,
      onNotConfigured: 'warn',
      makeTools,
    });
    const warnText = warnSpy.mock.calls.flat().join(' ');
    expect(warnText).toContain('Test not configured');
    expect(warnText).toContain('Server will start but tools will return errors');
    expect(makeTools).toHaveBeenCalledWith(null);
  });

  it('fails fast when client init returns null and policy is fail (sharepoint)', async () => {
    await expect(
      bootWorker({
        serverName: 'mcp-sharepoint',
        version: '1.0.0',
        displayName: 'SharePoint',
        initClient: async () => null,
        onNotConfigured: 'fail',
        makeTools: () => [],
      })
    ).rejects.toThrow('exit:1');
    expect(errorSpy.mock.calls.flat().join(' ')).toContain('SharePoint not configured');
  });

  it('uses a custom isConfigured predicate (slack _tokensStatus)', async () => {
    const makeHealthCheck = vi.fn(() => async () => {});
    await bootWorker({
      serverName: 'mcp-slack',
      version: '1.0.0',
      displayName: 'Slack',
      initClient: async () => ({ _tokensStatus: 'missing' }),
      isConfigured: (c) => (c as { _tokensStatus: string })._tokensStatus === 'present',
      makeTools: () => [],
      makeHealthCheck,
    });
    expect(warnSpy.mock.calls.flat().join(' ')).toContain('Slack not configured');
    expect(makeHealthCheck).toHaveBeenCalledWith({ _tokensStatus: 'missing' }, false);
  });

  it('skips client init entirely for credential-free workers (office)', async () => {
    const makeTools = vi.fn(() => []);
    await bootWorker({
      serverName: 'mcp-office',
      version: '1.0.0',
      makeTools,
    });
    expect(makeTools).toHaveBeenCalledWith(null);
    expect(warnSpy.mock.calls.flat().join(' ')).not.toContain('not configured');
  });

  it('omits healthCheck when makeHealthCheck is not provided', async () => {
    await bootWorker({ serverName: 'mcp-test', version: '1.0.0', makeTools: () => [] });
    const opts = createMCPServerMock.mock.calls[0][0] as Record<string, unknown>;
    expect('healthCheck' in opts).toBe(false);
  });
  describe('credentials mode', () => {
    let dir: string;
    const savedTokensDir = process.env.TOKENS_DIR;

    beforeEach(() => {
      dir = mkdtempSync(join(tmpdir(), 'boot-credentials-'));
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

    const bootWithCredentials = (extra: Record<string, unknown> = {}) => {
      const makeClient = vi.fn((values: Readonly<Record<string, string>>) => ({ ...values }));
      const makeTools = vi.fn(() => []);
      const booted = bootWorker({
        serverName: 'mcp-test',
        version: '1.0.0',
        displayName: 'Test',
        credentials: { required: ['token'] },
        makeClient,
        makeTools,
        ...extra,
      });
      return { booted, makeClient, makeTools };
    };
    const servedHealthCheck = () =>
      (createMCPServerMock.mock.calls[0][0] as { healthCheck: () => Promise<void> }).healthCheck;

    it('starts without credential files and builds no client at start', async () => {
      const { booted, makeClient, makeTools } = bootWithCredentials();
      await expect(booted).resolves.toBe(4321);
      expect(makeClient).not.toHaveBeenCalled();
      expect(makeTools).toHaveBeenCalledWith(expect.any(Function));
      expect(exitSpy).not.toHaveBeenCalled();
    });

    it('hands makeTools a getClient that follows the files on every call', async () => {
      const { booted, makeTools } = bootWithCredentials();
      await booted;
      const getClient = (makeTools.mock.calls[0] as unknown as [() => Promise<unknown>])[0];
      await expect(getClient()).rejects.toBeInstanceOf(NotConfiguredError);
      writeFileSync(join(dir, 'token'), 'one');
      await expect(getClient()).resolves.toEqual({ token: 'one' });
      writeFileSync(join(dir, 'token'), 'two');
      await expect(getClient()).resolves.toEqual({ token: 'two' });
      rmSync(join(dir, 'token'));
      await expect(getClient()).rejects.toThrow(notConfiguredMessage('Test'));
    });

    it('serves a health check that fails while not configured and passes once configured', async () => {
      await bootWithCredentials().booted;
      const healthCheck = servedHealthCheck();
      await expect(healthCheck()).rejects.toThrow(notConfiguredMessage('Test'));
      writeFileSync(join(dir, 'token'), 'one');
      await expect(healthCheck()).resolves.toBeUndefined();
    });

    it('serves the health check built by makeHealthCheck from getClient', async () => {
      const custom = async () => {};
      const makeHealthCheck = vi.fn(() => custom);
      await bootWithCredentials({ makeHealthCheck }).booted;
      expect(makeHealthCheck).toHaveBeenCalledWith(expect.any(Function));
      expect(servedHealthCheck()).toBe(custom);
    });

    it('defaults displayName to serverName in the not-configured error', async () => {
      const makeTools = vi.fn(() => []);
      await bootWorker({
        serverName: 'mcp-thing',
        version: '1.0.0',
        credentials: { required: ['token'] },
        makeClient: () => ({}),
        makeTools,
      });
      const getClient = (makeTools.mock.calls[0] as unknown as [() => Promise<unknown>])[0];
      await expect(getClient()).rejects.toThrow('mcp-thing not configured');
    });
  });
});
