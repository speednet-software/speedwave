import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

const { bootWorkerMock } = vi.hoisted(() => ({ bootWorkerMock: vi.fn() }));

vi.mock('@speedwave/mcp-shared', async () => {
  const actual =
    await vi.importActual<typeof import('@speedwave/mcp-shared')>('@speedwave/mcp-shared');
  return {
    ...actual,
    bootWorker: bootWorkerMock,
  };
});

vi.mock('./client.js', () => ({
  SHAREPOINT_CREDENTIALS: { required: ['access_token', 'site_id'] },
  createSharePointClient: vi.fn(),
}));

const flushPromises = async () => {
  await new Promise((resolve) => setTimeout(resolve, 0));
};

describe('MCP SharePoint Server entry', () => {
  const originalEnv = { ...process.env };

  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
    process.env = { ...originalEnv, MCP_SHAREPOINT_AUTH_TOKEN: 'test-token' };
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    bootWorkerMock.mockResolvedValue(3002);
  });

  afterEach(() => {
    process.env = { ...originalEnv };
    vi.restoreAllMocks();
  });

  it('boots with the credential files, the client factory and the auth env', async () => {
    await import('./index.js');
    await flushPromises();

    const opts = bootWorkerMock.mock.calls[0][0];
    expect(opts.serverName).toBe('mcp-sharepoint');
    expect(opts.displayName).toBe('SharePoint');
    expect(opts.authTokenEnv).toBe('MCP_SHAREPOINT_AUTH_TOKEN');
    expect(opts.credentials).toEqual({ required: ['access_token', 'site_id'] });
    expect(opts.host).toBe('0.0.0.0');
  });

  it('health check resolves when there is no token-save error', async () => {
    await import('./index.js');
    await flushPromises();

    const opts = bootWorkerMock.mock.calls[0][0];
    const client = { getHealthStatus: vi.fn().mockReturnValue({ tokenSaveError: null }) };
    await expect(opts.makeHealthCheck(async () => client)()).resolves.toBeUndefined();
  });

  it('health check throws when token refresh has failed', async () => {
    await import('./index.js');
    await flushPromises();

    const opts = bootWorkerMock.mock.calls[0][0];
    const client = {
      getHealthStatus: vi.fn().mockReturnValue({ tokenSaveError: 'EACCES: permission denied' }),
    };
    await expect(opts.makeHealthCheck(async () => client)()).rejects.toThrow(
      'Token refresh failed'
    );
  });

  it('health check throws when the connection resolve failed', async () => {
    await import('./index.js');
    await flushPromises();

    const opts = bootWorkerMock.mock.calls[0][0];
    const client = {
      getHealthStatus: vi
        .fn()
        .mockReturnValue({ connection: 'failed', connectionError: 'site not found' }),
    };
    await expect(opts.makeHealthCheck(async () => client)()).rejects.toThrow(
      /SharePoint siteId resolve failed/
    );
  });

  it('health check reports the not-configured error when a credential file is missing', async () => {
    await import('./index.js');
    await flushPromises();

    const opts = bootWorkerMock.mock.calls[0][0];
    const getClient = async () => {
      throw new Error('SharePoint is not configured');
    };
    await expect(opts.makeHealthCheck(getClient)()).rejects.toThrow('not configured');
  });

  it('exits when bootWorker rejects (fatal-error trap)', async () => {
    bootWorkerMock.mockRejectedValue(new Error('Unexpected crash'));
    const exitSpy = vi
      .spyOn(process, 'exit')
      .mockImplementation((() => {}) as unknown as typeof process.exit);

    await import('./index.js');
    await flushPromises();

    expect(exitSpy).toHaveBeenCalledWith(1);
    expect(console.error).toHaveBeenCalledWith(
      expect.stringContaining('Fatal error'),
      expect.any(Error)
    );
  });
});
