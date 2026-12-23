import { describe, it, expect, vi, beforeEach, afterEach, beforeAll, afterAll } from 'vitest';
import {
  createGitLabBridge,
  createSlackBridge,
  createSharePointBridge,
  createRedmineBridge,
  createOsBridge,
  callWorker,
  isWorkerAvailable,
  getAvailableServices,
  clearWorkerCache,
  parseServiceError,
  getRequestTimeout,
  initializeAllBridges,
  STARTUP_HEALTH_RETRIES,
  STARTUP_RETRY_DELAYS_MS,
  parseResponse,
  buildWorkerHeaders,
  _clearWorkerSessionCacheForTesting,
} from './http-bridge.js';
import { LATEST_PROTOCOL_VERSION, HOST_GATEWAY_ALIAS } from '@speedwave/mcp-shared';
import {
  getServiceMethods,
  stopBackgroundRefresh,
  TOOL_REGISTRY,
  buildServiceBridge,
  resetServiceCaches,
} from './tool-registry.js';
import { populateRegistryWithMockTools, _resetRegistryForTesting } from './test-helpers.js';
import * as authTokens from './auth-tokens.js';
import { inspect } from 'node:util';

describe('http-bridge', () => {
  beforeAll(() => {
    _resetRegistryForTesting();
    populateRegistryWithMockTools();
  });

  afterAll(() => {
    stopBackgroundRefresh();
  });

  const savedEnv: Record<string, string | undefined> = {};

  beforeEach(() => {
    const builtInServices = ['slack', 'sharepoint', 'redmine', 'gitlab', 'os'];
    for (let i = 0; i < builtInServices.length; i++) {
      const svc = builtInServices[i];
      const key = `WORKER_${svc.toUpperCase()}_URL`;
      savedEnv[key] = process.env[key];
      process.env[key] = `http://mcp-${svc}:${3001 + i}`;
    }
  });

  afterEach(() => {
    for (const key of Object.keys(savedEnv)) {
      if (savedEnv[key] === undefined) {
        delete process.env[key];
      } else {
        process.env[key] = savedEnv[key];
      }
    }
  });

  describe('callWorker', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('should call worker with correct JSON-RPC format', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: '{"success":true}' }],
          },
        }),
      });

      await callWorker('gitlab', 'list_branches', { project_id: '1' });

      expect(fetchMock).toHaveBeenCalledWith(
        expect.stringContaining('gitlab'),
        expect.objectContaining({
          method: 'POST',
          headers: expect.objectContaining({
            'Content-Type': 'application/json',
            Accept: 'application/json, text/event-stream',
            'MCP-Protocol-Version': LATEST_PROTOCOL_VERSION,
          }),
          body: expect.stringContaining('list_branches'),
        })
      );

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.method).toBe('tools/call');
      expect(callBody.params.name).toBe('list_branches');
      expect(callBody.params.arguments).toEqual({ project_id: '1' });
    });

    it('should parse JSON response from worker', async () => {
      const mockData = { branches: ['main', 'develop'] };
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: JSON.stringify(mockData) }],
          },
        }),
      });

      const result = await callWorker('gitlab', 'list_branches', {});

      expect(result).toEqual(mockData);
    });

    it('should handle worker errors', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          error: {
            code: -32000,
            message: 'Worker error: GitLab not configured',
          },
        }),
      });

      await expect(callWorker('gitlab', 'list_branches', {})).rejects.toThrow(
        'Worker gitlab error: Worker error: GitLab not configured'
      );
    });

    it('should handle HTTP errors', async () => {
      fetchMock.mockResolvedValue({
        ok: false,
        status: 500,
        statusText: 'Internal Server Error',
      });

      await expect(callWorker('gitlab', 'list_branches', {})).rejects.toThrow(
        'Worker gitlab returned 500: Internal Server Error'
      );
    });

    it('should handle timeout', async () => {
      fetchMock.mockImplementation((_url: string, options?: { signal?: AbortSignal }) => {
        return new Promise((_, reject) => {
          if (options?.signal) {
            options.signal.addEventListener('abort', () => {
              const error = new DOMException('The operation was aborted', 'TimeoutError');
              reject(error);
            });
          }
        });
      });

      await expect(callWorker('gitlab', 'list_branches', {}, { timeoutMs: 50 })).rejects.toThrow(
        'timeout after 50ms'
      );
    }, 1000);
  });

  describe('REQUEST_TIMEOUT configuration', () => {
    it('should return current timeout value via getRequestTimeout()', () => {
      const timeout = getRequestTimeout();
      expect(typeof timeout).toBe('number');
      expect(timeout).toBeGreaterThan(0);
    });

    it('should use default 120000ms (2 min) when WORKER_REQUEST_TIMEOUT env not set', () => {
      const timeout = getRequestTimeout();
      if (!process.env.WORKER_REQUEST_TIMEOUT) {
        expect(timeout).toBe(120000);
      } else {
        expect(timeout).toBe(parseInt(process.env.WORKER_REQUEST_TIMEOUT, 10));
      }
    });

    it('should use timeout from callWorker options over default', async () => {
      const fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;

      fetchMock.mockImplementation((_url: string, options?: { signal?: AbortSignal }) => {
        return new Promise((_, reject) => {
          if (options?.signal) {
            options.signal.addEventListener('abort', () => {
              const error = new DOMException('The operation was aborted', 'TimeoutError');
              reject(error);
            });
          }
        });
      });

      const customTimeout = 50;
      await expect(callWorker('gitlab', 'test', {}, { timeoutMs: customTimeout })).rejects.toThrow(
        `timeout after ${customTimeout}ms`
      );

      vi.restoreAllMocks();
    }, 1000);
  });

  describe('isWorkerAvailable', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('should return true when MCP ping succeeds', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
      });

      const result = await isWorkerAvailable('gitlab');

      expect(result).toBe(true);
      expect(fetchMock).toHaveBeenCalledTimes(1);
      const callUrl = fetchMock.mock.calls[0][0] as string;
      expect(callUrl).not.toContain('/health');
    });

    it('should return true via /health fallback when ping fails', async () => {
      let callCount = 0;
      fetchMock.mockImplementation(() => {
        callCount++;
        if (callCount === 1) return Promise.reject(new Error('ping failed'));
        return Promise.resolve({ ok: true });
      });

      const result = await isWorkerAvailable('gitlab');

      expect(result).toBe(true);
      expect(fetchMock).toHaveBeenCalledTimes(2);
      const secondCallUrl = fetchMock.mock.calls[1][0] as string;
      expect(secondCallUrl).toContain('/health');
    });

    it('should return false when both ping and /health fail', async () => {
      fetchMock.mockRejectedValue(new Error('Network error'));

      const result = await isWorkerAvailable('redmine');

      expect(result).toBe(false);
    });

    it('should return false when ping returns error and /health is not ok', async () => {
      let callCount = 0;
      fetchMock.mockImplementation(() => {
        callCount++;
        if (callCount === 1) {
          return Promise.resolve({
            ok: true,
            headers: new Headers({ 'content-type': 'application/json' }),
            json: async () => ({
              jsonrpc: '2.0',
              id: '1',
              error: { code: -32601, message: 'Method not found' },
            }),
          });
        }
        return Promise.resolve({ ok: false });
      });

      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
    });

    it('should use cache when available', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
      });

      await isWorkerAvailable('sharepoint');
      expect(fetchMock).toHaveBeenCalledTimes(1);

      await isWorkerAvailable('sharepoint');
      expect(fetchMock).toHaveBeenCalledTimes(1);
    });
  });

  describe('getAvailableServices', () => {
    let fetchMock: ReturnType<typeof vi.fn>;
    const origEnabled = process.env.ENABLED_SERVICES;

    beforeEach(() => {
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
      process.env.ENABLED_SERVICES = 'slack,sharepoint,redmine,gitlab,os';
      resetServiceCaches();
    });

    afterEach(() => {
      vi.restoreAllMocks();
      if (origEnabled === undefined) {
        delete process.env.ENABLED_SERVICES;
      } else {
        process.env.ENABLED_SERVICES = origEnabled;
      }
      resetServiceCaches();
    });

    it('should return list of available services', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
      });

      const services = await getAvailableServices();

      expect(services.length).toBe(5);
      expect(services).toContain('gitlab');
      expect(services).toContain('slack');
      expect(services).toContain('os');
    });

    it('should filter out unavailable services', async () => {
      fetchMock.mockImplementation((url: string) => {
        if (!url.includes('/health')) {
          if (url.includes('gitlab') || url.includes('slack')) {
            return Promise.resolve({
              ok: true,
              headers: new Headers({ 'content-type': 'application/json' }),
              json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
            });
          }
          return Promise.reject(new Error('Connection refused'));
        }
        return Promise.resolve({ ok: false });
      });

      const services = await getAvailableServices();

      expect(services).toContain('gitlab');
      expect(services).toContain('slack');
      expect(services).not.toContain('redmine');
      expect(services).not.toContain('sharepoint');
    });
  });

  describe('createGitLabBridge', () => {
    let fetchMock: ReturnType<typeof vi.fn>;
    let bridge: ReturnType<typeof createGitLabBridge>;

    beforeEach(() => {
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
      bridge = createGitLabBridge();

      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: '{}' }],
          },
        }),
      });
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('should define all GitLab methods from registry', () => {
      const expectedMethods = getServiceMethods('gitlab');

      expect(Object.keys(bridge).sort()).toEqual(expectedMethods.sort());

      expectedMethods.forEach((method) => {
        expect(bridge).toHaveProperty(method);
        expect(typeof bridge[method as keyof typeof bridge]).toBe('function');
      });
    });

    it('should include essential MR methods', () => {
      expect(bridge).toHaveProperty('listMrIds');
      expect(bridge).toHaveProperty('getMrFull');
      expect(bridge).toHaveProperty('createMergeRequest');
      expect(bridge).toHaveProperty('approveMergeRequest');
      expect(bridge).toHaveProperty('mergeMergeRequest');
    });

    it('should include branch methods', () => {
      expect(bridge).toHaveProperty('listBranches');
      expect(bridge).toHaveProperty('createBranch');
      expect(bridge).toHaveProperty('deleteBranch');
    });

    it('should call worker with correct method name for listBranches', async () => {
      await bridge.listBranches({ project_id: '1' });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('listBranches');
      expect(callBody.params.arguments).toEqual({ project_id: '1' });
    });

    it('should call worker with correct method name for getBranch', async () => {
      await bridge.getBranch({ project_id: '1', branch: 'main' });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('getBranch');
      expect(callBody.params.arguments).toEqual({ project_id: '1', branch: 'main' });
    });

    it('should call worker with correct method name for createBranch', async () => {
      await bridge.createBranch({ project_id: '1', branch: 'feature', ref: 'main' });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('createBranch');
      expect(callBody.params.arguments).toEqual({
        project_id: '1',
        branch: 'feature',
        ref: 'main',
      });
    });

    it('should call worker with correct method name for deleteBranch', async () => {
      await bridge.deleteBranch({ project_id: '1', branch: 'old-feature' });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('deleteBranch');
      expect(callBody.params.arguments).toEqual({ project_id: '1', branch: 'old-feature' });
    });

    it('should call worker with correct method name for compareBranches', async () => {
      await bridge.compareBranches({ project_id: '1', from: 'main', to: 'develop' });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('compareBranches');
      expect(callBody.params.arguments).toEqual({ project_id: '1', from: 'main', to: 'develop' });
    });

    it('should call worker with correct method name for listMrNotes', async () => {
      await bridge.listMrNotes({ project_id: '1', mr_iid: 123 });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('listMrNotes');
      expect(callBody.params.arguments).toEqual({ project_id: '1', mr_iid: 123 });
    });

    it('should call worker with correct method name for createMrNote', async () => {
      await bridge.createMrNote({ project_id: '1', mr_iid: 123, body: 'LGTM' });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('createMrNote');
      expect(callBody.params.arguments).toEqual({
        project_id: '1',
        mr_iid: 123,
        body: 'LGTM',
      });
    });

    it('should call worker with correct method name for getTree', async () => {
      await bridge.getTree({ project_id: '1', path: 'src', recursive: true });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('getTree');
      expect(callBody.params.arguments).toEqual({ project_id: '1', path: 'src', recursive: true });
    });

    it('should call worker with correct method name for getFile', async () => {
      await bridge.getFile({ project_id: '1', file_path: 'README.md', ref: 'main' });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('getFile');
      expect(callBody.params.arguments).toEqual({
        project_id: '1',
        file_path: 'README.md',
        ref: 'main',
      });
    });

    it('should call worker with correct method name for listArtifacts', async () => {
      await bridge.listArtifacts({ project_id: '1', pipeline_id: 456 });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('listArtifacts');
      expect(callBody.params.arguments).toEqual({ project_id: '1', pipeline_id: 456 });
    });

    it('should call worker with correct method name for deleteArtifacts', async () => {
      await bridge.deleteArtifacts({ project_id: '1', job_id: 789 });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('deleteArtifacts');
      expect(callBody.params.arguments).toEqual({ project_id: '1', job_id: 789 });
    });

    it('should call worker with correct method name for listCommits', async () => {
      await bridge.listCommits({ project_id: '1', ref: 'main', limit: 10 });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('listCommits');
      expect(callBody.params.arguments).toEqual({ project_id: '1', ref: 'main', limit: 10 });
    });

    it('should call worker with correct method name for searchCommits', async () => {
      await bridge.searchCommits({ project_id: '1', query: 'fix bug', limit: 5 });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('searchCommits');
      expect(callBody.params.arguments).toEqual({ project_id: '1', query: 'fix bug', limit: 5 });
    });

    it('should call worker with correct method name for listIssues', async () => {
      await bridge.listIssues({ project_id: '1', state: 'opened', limit: 20 });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('listIssues');
      expect(callBody.params.arguments).toEqual({ project_id: '1', state: 'opened', limit: 20 });
    });

    it('should call worker with correct method name for createIssue', async () => {
      await bridge.createIssue({
        project_id: '1',
        title: 'Bug report',
        description: 'Found a bug',
      });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('createIssue');
      expect(callBody.params.arguments).toEqual({
        project_id: '1',
        title: 'Bug report',
        description: 'Found a bug',
      });
    });

    it('should call worker with correct method name for closeIssue', async () => {
      await bridge.closeIssue({ project_id: '1', issue_iid: 42 });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('closeIssue');
      expect(callBody.params.arguments).toEqual({ project_id: '1', issue_iid: 42 });
    });

    it('should call worker with correct method name for createLabel', async () => {
      await bridge.createLabel({
        project_id: '1',
        name: 'bug',
        color: '#FF0000',
        description: 'Bug reports',
      });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.name).toBe('createLabel');
      expect(callBody.params.arguments).toEqual({
        project_id: '1',
        name: 'bug',
        color: '#FF0000',
        description: 'Bug reports',
      });
    });

    it('should pass parameters correctly for complex objects', async () => {
      await bridge.triggerPipeline({
        project_id: '1',
        ref: 'main',
        variables: [
          { key: 'ENV', value: 'production' },
          { key: 'VERSION', value: '1.0.0' },
        ],
      });

      const callBody = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(callBody.params.arguments.variables).toEqual([
        { key: 'ENV', value: 'production' },
        { key: 'VERSION', value: '1.0.0' },
      ]);
    });
  });

  describe('createSlackBridge', () => {
    it('should define all Slack methods', () => {
      const bridge = createSlackBridge();

      expect(bridge).toHaveProperty('listChannelIds');
      expect(bridge).toHaveProperty('getChannelMessages');
      expect(bridge).toHaveProperty('sendChannel');
      expect(bridge).toHaveProperty('getUsers');
      expect(Object.keys(bridge).length).toBe(4);
    });
  });

  describe('createSharePointBridge', () => {
    it('should define all SharePoint methods', () => {
      const bridge = createSharePointBridge();

      expect(bridge).toHaveProperty('listFileIds');
      expect(bridge).toHaveProperty('getFileFull');
      expect(bridge).toHaveProperty('downloadFile');
      expect(bridge).toHaveProperty('uploadFile');
      expect(bridge).toHaveProperty('getCurrentUser');
      expect(Object.keys(bridge).length).toBe(5);
    });
  });

  describe('createRedmineBridge', () => {
    it('should define all Redmine methods from registry', () => {
      const bridge = createRedmineBridge();
      const expectedMethods = getServiceMethods('redmine');

      expect(Object.keys(bridge).sort()).toEqual(expectedMethods.sort());

      expectedMethods.forEach((method) => {
        expect(bridge).toHaveProperty(method);
        expect(typeof bridge[method as keyof typeof bridge]).toBe('function');
      });
    });

    it('should include essential issue methods', () => {
      const bridge = createRedmineBridge();
      expect(bridge).toHaveProperty('listIssueIds');
      expect(bridge).toHaveProperty('getIssueFull');
      expect(bridge).toHaveProperty('createIssue');
      expect(bridge).toHaveProperty('updateIssue');
    });

    it('should include relation methods (regression test)', () => {
      const bridge = createRedmineBridge();
      expect(bridge).toHaveProperty('listRelations');
      expect(bridge).toHaveProperty('createRelation');
      expect(bridge).toHaveProperty('deleteRelation');
    });
  });

  describe('createOsBridge', () => {
    it('should define all 26 OS methods', () => {
      const bridge = createOsBridge();

      expect(Object.keys(bridge).length).toBe(26);

      expect(bridge).toHaveProperty('listReminderLists');
      expect(bridge).toHaveProperty('listReminders');
      expect(bridge).toHaveProperty('getReminder');
      expect(bridge).toHaveProperty('createReminder');
      expect(bridge).toHaveProperty('updateReminder');
      expect(bridge).toHaveProperty('completeReminder');

      expect(bridge).toHaveProperty('listCalendars');
      expect(bridge).toHaveProperty('listEvents');
      expect(bridge).toHaveProperty('getEvent');
      expect(bridge).toHaveProperty('createEvent');
      expect(bridge).toHaveProperty('updateEvent');
      expect(bridge).toHaveProperty('deleteEvent');

      expect(bridge).toHaveProperty('detectMailClients');
      expect(bridge).toHaveProperty('listMailboxes');
      expect(bridge).toHaveProperty('listEmails');
      expect(bridge).toHaveProperty('getEmail');
      expect(bridge).toHaveProperty('searchEmails');
      expect(bridge).toHaveProperty('sendEmail');
      expect(bridge).toHaveProperty('replyToEmail');

      expect(bridge).toHaveProperty('listNoteFolders');
      expect(bridge).toHaveProperty('listNotes');
      expect(bridge).toHaveProperty('getNote');
      expect(bridge).toHaveProperty('searchNotes');
      expect(bridge).toHaveProperty('createNote');
      expect(bridge).toHaveProperty('updateNote');
      expect(bridge).toHaveProperty('deleteNote');
    });
  });

  describe('plugin service bridge', () => {
    it('should create bridge for plugin service when registered', () => {
      const mutableRegistry = TOOL_REGISTRY as Record<
        string,
        Record<string, Record<string, unknown>>
      >;
      mutableRegistry['example-plugin'] = {
        searchCustomers: {
          name: 'searchCustomers',
          service: 'example-plugin',
          description: 'Search CRM customers',
          inputSchema: { type: 'object', properties: {} },
          keywords: ['crm'],
          example: '',
          deferLoading: false,
        },
      };

      process.env.WORKER_EXAMPLE_PLUGIN_URL = 'http://mcp-example-plugin:4010';

      const bridge = buildServiceBridge('example-plugin', callWorker);

      expect(bridge).toHaveProperty('searchCustomers');
      expect(typeof bridge.searchCustomers).toBe('function');

      delete mutableRegistry['example-plugin'];
      delete process.env.WORKER_EXAMPLE_PLUGIN_URL;
    });

    it('should create bridge for plugin service from ENABLED_SERVICES via initializeAllBridges', async () => {
      vi.useFakeTimers();

      const mutableRegistry = TOOL_REGISTRY as Record<
        string,
        Record<string, Record<string, unknown>>
      >;
      mutableRegistry['analytics'] = {
        runReport: {
          name: 'runReport',
          service: 'analytics',
          description: 'Run analytics report',
          inputSchema: { type: 'object', properties: {} },
          keywords: ['report'],
          example: '',
          deferLoading: false,
        },
      };

      const origEnabled = process.env.ENABLED_SERVICES;
      process.env.ENABLED_SERVICES = 'gitlab,analytics';
      process.env.WORKER_ANALYTICS_URL = 'http://mcp-analytics:4020';

      const { resetServiceCaches } = await import('./tool-registry.js');
      resetServiceCaches();

      const fetchMock = vi.fn().mockRejectedValue(new Error('Connection refused'));
      global.fetch = fetchMock as unknown as typeof fetch;

      const bridgesPromise = initializeAllBridges();
      for (let i = 0; i < STARTUP_HEALTH_RETRIES; i++) {
        await vi.advanceTimersByTimeAsync(STARTUP_RETRY_DELAYS_MS[i]);
      }
      const bridges = await bridgesPromise;

      expect(bridges['analytics']).not.toBeNull();
      expect(bridges['analytics']).toHaveProperty('runReport');
      expect(typeof bridges['analytics']!.runReport).toBe('function');

      delete mutableRegistry['analytics'];
      delete process.env.WORKER_ANALYTICS_URL;
      if (origEnabled === undefined) {
        delete process.env.ENABLED_SERVICES;
      } else {
        process.env.ENABLED_SERVICES = origEnabled;
      }
      resetServiceCaches();
      vi.useRealTimers();
      vi.restoreAllMocks();
    });

    it('resolves WORKER_*_URL for hyphenated slug via deriveWorkerEnv normalization', () => {
      const mutableRegistry = TOOL_REGISTRY as Record<
        string,
        Record<string, Record<string, unknown>>
      >;
      mutableRegistry['my-cool-plugin'] = {
        doThing: {
          name: 'doThing',
          service: 'my-cool-plugin',
          description: 'Do a thing',
          inputSchema: { type: 'object', properties: {} },
          keywords: ['thing'],
          example: '',
          deferLoading: false,
        },
      };

      process.env.WORKER_MY_COOL_PLUGIN_URL = 'http://mcp-my-cool-plugin:4030';

      const bridge = buildServiceBridge('my-cool-plugin', callWorker);

      expect(bridge).toHaveProperty('doThing');
      expect(typeof bridge.doThing).toBe('function');

      delete process.env.WORKER_MY_COOL_PLUGIN_URL;
      process.env['WORKER_MY-COOL-PLUGIN_URL'] = 'http://wrong:4030';
      const bridge2 = buildServiceBridge('my-cool-plugin', callWorker);
      expect(bridge2).toHaveProperty('doThing');

      delete mutableRegistry['my-cool-plugin'];
      delete process.env['WORKER_MY-COOL-PLUGIN_URL'];
    });
  });

  describe('callWorker - unreachable browser endpoint', () => {
    const DESKTOP_HINT =
      'The browser integration needs Speedwave Desktop. Ask the user to open Speedwave Desktop, then call the tool again.';
    let fetchMock: ReturnType<typeof vi.fn>;

    function connectionFailure(code: string): Error {
      return Object.assign(new TypeError('fetch failed'), {
        cause: Object.assign(new Error(`connect ${code} 192.168.5.2:41234`), { code }),
      });
    }

    beforeEach(() => {
      process.env.WORKER_BROWSER_URL = 'http://host.docker.internal:41234';
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      delete process.env.WORKER_BROWSER_URL;
      vi.restoreAllMocks();
    });

    it.each(['ECONNREFUSED', 'ECONNRESET', 'ETIMEDOUT', 'ENOTFOUND', 'UND_ERR_CONNECT_TIMEOUT'])(
      'teaches to open Speedwave Desktop when the connection fails with %s',
      async (code) => {
        fetchMock.mockRejectedValue(connectionFailure(code));
        const failure = callWorker('browser', 'listTabs', {});
        await expect(failure).rejects.toThrow(DESKTOP_HINT);
        await expect(failure).rejects.toMatchObject({ code: 'SERVICE_UNREACHABLE' });
      }
    );

    it('logs the connection code and the error class, never the message', async () => {
      const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
      fetchMock.mockRejectedValue(
        Object.assign(new TypeError('fetch failed SENTINEL-997-outer'), {
          cause: Object.assign(new Error('connect SENTINEL-997-cause'), { code: 'ECONNREFUSED' }),
        })
      );
      await expect(callWorker('browser', 'listTabs', {})).rejects.toThrow(DESKTOP_HINT);
      const logged = warn.mock.calls.map((args) => args.join(' ')).join('\n');
      expect(logged).toContain('unreachable: code=ECONNREFUSED name=TypeError');
      expect(logged).not.toContain('SENTINEL-997');
    });

    it('reads the code on the error itself too', async () => {
      fetchMock.mockRejectedValue(Object.assign(new Error('refused'), { code: 'ECONNREFUSED' }));
      await expect(callWorker('browser', 'listTabs', {})).rejects.toThrow(DESKTOP_HINT);
    });

    it('keeps the timeout of a request Desktop accepted', async () => {
      fetchMock.mockRejectedValue(new DOMException('The operation was aborted', 'TimeoutError'));
      await expect(callWorker('browser', 'readPage', {}, { timeoutMs: 50 })).rejects.toThrow(
        'Worker browser timeout after 50ms'
      );
    });

    it('keeps other failures of the browser endpoint', async () => {
      fetchMock.mockRejectedValue(new TypeError('fetch failed'));
      await expect(callWorker('browser', 'listTabs', {})).rejects.toThrow('fetch failed');
    });

    it('keeps a refused connection of another service as it is', async () => {
      fetchMock.mockRejectedValue(connectionFailure('ECONNREFUSED'));
      const failure = callWorker('gitlab', 'list_branches', {});
      await expect(failure).rejects.toThrow('fetch failed');
      await expect(failure).rejects.not.toMatchObject({ code: 'SERVICE_UNREACHABLE' });
    });
  });

  describe('callWorker - additional edge cases', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('should handle worker response with isError flag', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: 'Error: Service not configured' }],
            isError: true,
          },
        }),
      });

      await expect(callWorker('gitlab', 'list_branches', {})).rejects.toThrow(
        'Error: Service not configured'
      );
    });

    describe('error code logged for an isError result', () => {
      function failWith(text: string): Promise<unknown> {
        fetchMock.mockResolvedValue({
          ok: true,
          headers: new Headers({ 'content-type': 'application/json' }),
          json: async () => ({
            jsonrpc: '2.0',
            id: '123',
            result: { content: [{ type: 'text', text }], isError: true },
          }),
        });
        return callWorker('gitlab', 'getPullRequest', {}).catch(() => undefined);
      }

      it.each([
        ['a code in JSON text', '{"code":"READ_FAILED","message":"x"}', 'READ_FAILED'],
        [
          'a browser network error',
          'page.goto: net::ERR_NAME_NOT_RESOLVED at x',
          'net::ERR_NAME_NOT_RESOLVED',
        ],
        ['an error class name', 'TimeoutError: waiting for selector', 'TimeoutError'],
        ['an HTTP status', 'Request failed with status code 404', 'HTTP_404'],
        ['an HTTP status after HTTP', 'HTTP 503 upstream', 'HTTP_503'],
        ['no recognised shape', 'PR #1 not found in acme/widgets', 'TOOL_ERROR'],
        ['a Playwright heading and prefix', '### Error\nError: TimeoutError: x', 'TimeoutError'],
        ['a Playwright heading', '### Error\nTargetClosedError: x', 'TargetClosedError'],
        [
          'a Playwright method prefix',
          'page.goto: net::ERR_CONNECTION_REFUSED',
          'net::ERR_CONNECTION_REFUSED',
        ],
        [
          'a class-shaped token in the middle',
          'Page says InvoiceOverdueError raised',
          'TOOL_ERROR',
        ],
        ['a class name that is not in the list', 'InvoiceOverdueError: x', 'TOOL_ERROR'],
        ['a status-shaped token in the middle', 'Order status: 200 shipped', 'TOOL_ERROR'],
        ['an HTTP prefix of a worker', 'HTTP 500: Request failed', 'HTTP_500'],
        ['an HTTP token in the middle', 'Page text HTTP 404 here', 'TOOL_ERROR'],
        ['a network token in the middle', 'text net::ERR_NAME_NOT_RESOLVED', 'TOOL_ERROR'],
        ['a JSON code that is not a code shape', '{"code":"order overdue"}', 'TOOL_ERROR'],
        [
          'the github not found message',
          'Resource not found in GitHub. Check the owner/repo and that your token has access.',
          'NOT_FOUND',
        ],
        [
          'the gitlab not found message',
          'Resource not found in GitLab. Verify the project_id/path and the ID/name argument are correct, then list valid values',
          'NOT_FOUND',
        ],
        [
          'the redmine not found message',
          'Resource not found in Redmine: issue_id=12345. Use listIssueIds first.',
          'NOT_FOUND',
        ],
        [
          'the redmine not found message without context',
          'Resource not found in Redmine.',
          'NOT_FOUND',
        ],
        [
          'the github permission message',
          'Permission denied. Your GitHub token is missing a required scope.',
          'PERMISSION_DENIED',
        ],
        [
          'the gitlab permission message',
          'Permission denied performing this GitLab operation. Your token likely lacks',
          'PERMISSION_DENIED',
        ],
        [
          'the redmine permission message',
          'Permission denied. Your Redmine API key may not have sufficient permissions.',
          'PERMISSION_DENIED',
        ],
        [
          'the github authentication message',
          'Authentication failed. Check your GitHub token. Configure this integration in the Speedwave Desktop app (Integrations tab).',
          'AUTH_FAILED',
        ],
        [
          'the gitlab authentication message',
          'Authentication failed. Check your GitLab token. Configure this integration',
          'AUTH_FAILED',
        ],
        [
          'the redmine authentication message',
          'Authentication failed. Check your Redmine API key. Configure this integration',
          'AUTH_FAILED',
        ],
        [
          'the github rate limit message',
          'GitHub API rate limit exceeded. Try again later.',
          'RATE_LIMITED',
        ],
        ['a phrase in the middle', 'Page says: Resource not found in the archive', 'TOOL_ERROR'],
        [
          'the Playwright navigation of a host that does not resolve',
          '### Error\nError: browserBackend.callTool: net::ERR_NAME_NOT_RESOLVED at http://x.invalid/\n  - navigating to "http://x.invalid/", waiting until "domcontentloaded"',
          'net::ERR_NAME_NOT_RESOLVED',
        ],
        [
          'the Playwright navigation of a refused connection',
          '### Error\nError: browserBackend.callTool: net::ERR_CONNECTION_REFUSED at http://127.0.0.1:9/',
          'net::ERR_CONNECTION_REFUSED',
        ],
        [
          'a method prefix with a space',
          'browser Backend.callTool: net::ERR_NAME_NOT_RESOLVED',
          'TOOL_ERROR',
        ],
        [
          'the Playwright ref that is not in the snapshot',
          '### Error\nError: Ref e42 not found in the current page snapshot. Try capturing new snapshot.',
          'REF_NOT_FOUND',
        ],
        [
          'the Playwright tool that does not exist',
          '### Error\nTool "browser_nope" not found',
          'NO_SUCH_TOOL',
        ],
        [
          'a parameter the tool does not declare',
          'Error: Invalid issue_key. getIssue does not accept this parameter, so the call was rejected and nothing was sent.',
          'INVALID_PARAM',
        ],
        [
          'a required parameter that is missing',
          'Error: Invalid project_id (received: undefined). getProjectFull requires project_id, so the call was rejected and nothing was sent.',
          'INVALID_PARAM',
        ],
        [
          'the atlassian not found message',
          'Error: Atlassian resource not found: Issue does not exist or you do not have permission to see it.',
          'NOT_FOUND',
        ],
        [
          'the atlassian permission message',
          'Error: Atlassian permission denied. The account may lack permission for this project/space.',
          'PERMISSION_DENIED',
        ],
        [
          'the atlassian authentication message',
          'Error: Atlassian authentication failed. Check the account email and API token.',
          'AUTH_FAILED',
        ],
        [
          'the atlassian rate limit message',
          'Error: Atlassian rate limit exceeded. Try again shortly.',
          'RATE_LIMITED',
        ],
        ['an Invalid word in the middle', 'Page says Invalid input here', 'TOOL_ERROR'],
        [
          'several parameters the tool does not declare',
          'Error: Invalid a, b and 2 more. listIssues does not accept these parameters, so the call was rejected and nothing was sent.',
          'INVALID_PARAM',
        ],
        [
          'the atlassian not found message without an API message',
          'Error: Atlassian resource not found. Check the key/ID and that the account has access.',
          'NOT_FOUND',
        ],
        [
          'the context7 invalid key message',
          "Error: Invalid API key (expected prefix 'ctx7sk_'). Remove the key in Settings.",
          'AUTH_FAILED',
        ],
        ['an Invalid message of another shape', 'Error: Invalid page range: [1,2]', 'TOOL_ERROR'],
        ['an Invalid path message', 'Error: Invalid path: security check failed.', 'TOOL_ERROR'],
        ['a Node invalid URL', 'TypeError: Invalid URL', 'TypeError'],
        ['a bare Invalid URL', 'Invalid URL', 'TOOL_ERROR'],
        [
          'undeclared parameter names with a dash, a dot and brackets',
          'Error: Invalid issue-key, fields.summary, labels[0]. getIssue does not accept these parameters, so the call was rejected and nothing was sent.',
          'INVALID_PARAM',
        ],
        ['a quoted value', "Error: Invalid color 'x'. Expected #RRGGBB", 'TOOL_ERROR'],
        [
          'a parenthesised rejection reason',
          'Error: Invalid sharepoint_path (security check failed)',
          'TOOL_ERROR',
        ],
      ])('logs the code for %s', async (_label, text, code) => {
        const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});

        await failWith(text);

        expect(errorSpy).toHaveBeenCalledWith(
          expect.stringContaining(`callWorker(gitlab, getPullRequest) failed: code=${code}`)
        );
      });

      it('keeps the message of an unrecognised error out of every console method', async () => {
        const spies = (['log', 'info', 'warn', 'error', 'debug'] as const).map((m) =>
          vi.spyOn(console, m).mockImplementation(() => {})
        );

        await failWith('Error: file SENTINEL-997-bridge has no access');
        await failWith('{"code":"SENTINEL-997-bridge"}');
        await failWith('TimeoutError: SENTINEL-997-bridge');
        await failWith(
          '### Error\nError: browserBackend.callTool: net::ERR_NAME_NOT_RESOLVED at http://SENTINEL-997-bridge.invalid/'
        );
        await failWith(
          '### Error\nError: Ref SENTINEL-997-bridge not found in the current page snapshot.'
        );
        await failWith('### Error\nTool "SENTINEL-997-bridge" not found');
        await failWith(
          'Error: Invalid SENTINEL-997-bridge. getIssue does not accept this parameter'
        );
        await failWith('Error: Atlassian resource not found: SENTINEL-997-bridge');

        expect(
          inspect(
            spies.map((s) => s.mock.calls),
            { depth: 8 }
          )
        ).not.toContain('SENTINEL-997');
      });

      it('hands the agent the full message unchanged', async () => {
        vi.spyOn(console, 'error').mockImplementation(() => {});
        fetchMock.mockResolvedValue({
          ok: true,
          headers: new Headers({ 'content-type': 'application/json' }),
          json: async () => ({
            jsonrpc: '2.0',
            id: '123',
            result: { content: [{ type: 'text', text: 'PR #1 not found' }], isError: true },
          }),
        });

        await expect(callWorker('gitlab', 'getPullRequest', {})).rejects.toThrow('PR #1 not found');
      });
    });

    it('should handle non-JSON text response', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: 'plain text response' }],
          },
        }),
      });

      const result = await callWorker('slack', 'send_channel', {});
      expect(result).toBe('plain text response');
    });

    it('should handle empty content array', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [],
          },
        }),
      });

      const result = await callWorker('slack', 'list_channels', {});
      expect(result).toEqual({ content: [] });
    });

    it('should handle missing content text', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text' }],
          },
        }),
      });

      const result = await callWorker('slack', 'test', {});
      expect(result).toBe('');
    });

    it('should handle unknown service', async () => {
      await expect(callWorker('unknown-service', 'test', {})).rejects.toThrow(
        'Unknown service: unknown-service'
      );
    });

    it('should use custom timeout when provided', async () => {
      fetchMock.mockImplementation((_url: string, options?: { signal?: AbortSignal }) => {
        return new Promise((_, reject) => {
          if (options?.signal) {
            options.signal.addEventListener('abort', () => {
              const error = new DOMException('The operation was aborted', 'TimeoutError');
              reject(error);
            });
          }
        });
      });

      await expect(callWorker('gitlab', 'test', {}, { timeoutMs: 100 })).rejects.toThrow(
        'timeout after 100ms'
      );
    }, 1000);

    it('should handle complex nested JSON response', async () => {
      const complexData = {
        nested: {
          deep: {
            data: [1, 2, 3],
            meta: { count: 3 },
          },
        },
      };

      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: JSON.stringify(complexData) }],
          },
        }),
      });

      const result = await callWorker('gitlab', 'test', {});
      expect(result).toEqual(complexData);
    });

    it('should resolve without timeout interference on successful response', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: '{"ok":true}' }],
          },
        }),
      });

      const result = await callWorker('slack', 'test', {});
      expect(result).toEqual({ ok: true });
    });

    it('should log code and name on failure, not the message', async () => {
      const consoleErrorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});

      fetchMock.mockRejectedValue(new Error('Network failure'));

      await expect(callWorker('gitlab', 'test', {})).rejects.toThrow('Network failure');
      expect(consoleErrorSpy).toHaveBeenCalledWith(
        expect.stringContaining(
          '[http-bridge] callWorker(gitlab, test) failed: code=UNKNOWN name=Error'
        )
      );
      expect(inspect(consoleErrorSpy.mock.calls, { depth: 8 })).not.toContain('Network failure');

      consoleErrorSpy.mockRestore();
    });

    it('should handle non-Error thrown values', async () => {
      fetchMock.mockRejectedValue('string error');

      await expect(callWorker('gitlab', 'test', {})).rejects.toBe('string error');
    });
  });

  describe('callWorker - Bearer auth header injection', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('sends Authorization: Bearer header when auth token exists', async () => {
      vi.spyOn(authTokens, 'getAuthToken').mockReturnValue('test-secret-token');

      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: { content: [{ type: 'text', text: '{"ok":true}' }] },
        }),
      });

      await callWorker('gitlab', 'list_branches', { project_id: '1' });

      expect(fetchMock).toHaveBeenCalledWith(
        expect.stringContaining('gitlab'),
        expect.objectContaining({
          method: 'POST',
          headers: expect.objectContaining({
            'Content-Type': 'application/json',
            Accept: 'application/json, text/event-stream',
            'MCP-Protocol-Version': LATEST_PROTOCOL_VERSION,
            Authorization: 'Bearer test-secret-token',
          }),
        })
      );
    });

    it('does not send Authorization header when no auth token', async () => {
      vi.spyOn(authTokens, 'getAuthToken').mockReturnValue(undefined);

      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: { content: [{ type: 'text', text: '{"ok":true}' }] },
        }),
      });

      await callWorker('gitlab', 'list_branches', { project_id: '1' });

      const calledHeaders = fetchMock.mock.calls[0][1].headers;
      expect(calledHeaders['Content-Type']).toBe('application/json');
      expect(calledHeaders['Accept']).toBe('application/json, text/event-stream');
      expect(calledHeaders['MCP-Protocol-Version']).toBe(LATEST_PROTOCOL_VERSION);
      expect(calledHeaders).not.toHaveProperty('Authorization');
    });
  });

  describe('callWorker - MCP session handling', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      _clearWorkerSessionCacheForTesting();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      _clearWorkerSessionCacheForTesting();
      vi.restoreAllMocks();
    });

    it('re-initialises session on 400 "not initialized" and retries', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body: string }) => {
        callCount++;
        const body = JSON.parse(options.body ?? '{}');

        if (callCount === 1) {
          return Promise.resolve({
            ok: false,
            status: 400,
            headers: new Headers({ 'content-type': 'text/plain' }),
            text: async () => 'Bad Request: Server not initialized',
          });
        }
        if (callCount === 2 && body.method === 'initialize') {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({
              'content-type': 'application/json',
              'Mcp-Session-Id': 'sess-123',
            }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: {
                protocolVersion: '2025-11-25',
                capabilities: {},
                serverInfo: { name: 'test', version: '1' },
              },
            }),
            text: async () =>
              JSON.stringify({
                jsonrpc: '2.0',
                id: body.id,
                result: {
                  protocolVersion: '2025-11-25',
                  capabilities: {},
                  serverInfo: { name: 'test', version: '1' },
                },
              }),
          });
        }
        if (callCount === 3 && body.method === 'notifications/initialized') {
          return Promise.resolve({
            ok: true,
            status: 202,
            headers: new Headers(),
            text: async () => '',
          });
        }
        if (callCount === 4) {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({ 'content-type': 'application/json' }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: { content: [{ type: 'text', text: '{"navigated":true}' }] },
            }),
          });
        }
        return Promise.reject(new Error(`Unexpected call #${callCount}`));
      });

      const result = await callWorker('gitlab', 'browser_navigate', { url: 'https://example.com' });
      expect(result).toEqual({ navigated: true });
      expect(callCount).toBe(4);

      const retryHeaders = fetchMock.mock.calls[3][1].headers;
      expect(retryHeaders['Mcp-Session-Id']).toBe('sess-123');
    });

    it('uses cached session on subsequent calls', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body: string }) => {
        callCount++;
        const body = JSON.parse(options.body ?? '{}');

        if (callCount === 1) {
          return Promise.resolve({
            ok: false,
            status: 400,
            headers: new Headers(),
            text: async () => 'Server not initialized',
          });
        }
        if (callCount === 2) {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({
              'content-type': 'application/json',
              'Mcp-Session-Id': 'cached-sess',
            }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: {
                protocolVersion: '2025-11-25',
                capabilities: {},
                serverInfo: { name: 'test', version: '1' },
              },
            }),
            text: async () => '{}',
          });
        }
        if (callCount === 3) {
          return Promise.resolve({
            ok: true,
            status: 202,
            headers: new Headers(),
            text: async () => '',
          });
        }
        return Promise.resolve({
          ok: true,
          status: 200,
          headers: new Headers({ 'content-type': 'application/json' }),
          json: async () => ({
            jsonrpc: '2.0',
            id: body.id,
            result: { content: [{ type: 'text', text: '{"ok":true}' }] },
          }),
        });
      });

      await callWorker('gitlab', 'test_tool', {});
      expect(callCount).toBe(4);

      await callWorker('gitlab', 'test_tool', {});
      expect(callCount).toBe(5);
      const secondCallHeaders = fetchMock.mock.calls[4][1].headers;
      expect(secondCallHeaders['Mcp-Session-Id']).toBe('cached-sess');
    });

    it('invalidates session on 404 and re-initialises', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body: string }) => {
        callCount++;
        const body = JSON.parse(options.body ?? '{}');

        if (callCount === 1) {
          return Promise.resolve({
            ok: false,
            status: 404,
            headers: new Headers(),
            text: async () => 'Not Found',
          });
        }
        if (callCount === 2) {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({
              'content-type': 'application/json',
              'Mcp-Session-Id': 'new-sess',
            }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: {
                protocolVersion: '2025-11-25',
                capabilities: {},
                serverInfo: { name: 'test', version: '1' },
              },
            }),
            text: async () => '{}',
          });
        }
        if (callCount === 3) {
          return Promise.resolve({
            ok: true,
            status: 202,
            headers: new Headers(),
            text: async () => '',
          });
        }
        return Promise.resolve({
          ok: true,
          status: 200,
          headers: new Headers({ 'content-type': 'application/json' }),
          json: async () => ({
            jsonrpc: '2.0',
            id: body.id,
            result: { content: [{ type: 'text', text: '{"recovered":true}' }] },
          }),
        });
      });

      const result = await callWorker('gitlab', 'test_tool', {});
      expect(result).toEqual({ recovered: true });
    });
  });

  describe('callWorker - multi-content responses', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('returns full content array when response includes non-text items', async () => {
      const multiContent = [
        { type: 'text', text: 'Screenshot taken' },
        { type: 'image', data: 'iVBORw0KGgo=', mimeType: 'image/png' },
      ];
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: { content: multiContent },
        }),
      });

      const result = await callWorker('gitlab', 'browser_screenshot', {});
      expect(result).toEqual(multiContent);
    });

    it('returns parsed JSON for single text-only content', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: { content: [{ type: 'text', text: '{"branches":["main"]}' }] },
        }),
      });

      const result = await callWorker('gitlab', 'list_branches', {});
      expect(result).toEqual({ branches: ['main'] });
    });

    it('joins multiple text items before JSON parsing', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [
              { type: 'text', text: 'Line 1' },
              { type: 'text', text: 'Line 2' },
            ],
          },
        }),
      });

      const result = await callWorker('gitlab', 'test_tool', {});
      expect(result).toBe('Line 1\nLine 2');
    });
  });

  describe('SSRF protection', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('should reject cloud metadata URL in callWorker', async () => {
      process.env.WORKER_GITLAB_URL = 'http://169.254.169.254:80';

      await expect(callWorker('gitlab', 'list_branches', {})).rejects.toThrow(
        'Unknown service: gitlab'
      );
      expect(fetchMock).not.toHaveBeenCalled();
    });

    it('should reject external hostname in isWorkerAvailable', async () => {
      process.env.WORKER_SLACK_URL = 'http://evil.com:3000';

      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      expect(fetchMock).not.toHaveBeenCalled();
    });

    it('should reject URL with pathname in callWorker', async () => {
      process.env.WORKER_REDMINE_URL = 'http://mcp-redmine:3000/admin/exec';

      await expect(callWorker('redmine', 'list_issues', {})).rejects.toThrow(
        'Unknown service: redmine'
      );
      expect(fetchMock).not.toHaveBeenCalled();
    });

    it('should accept host gateway URL for OS worker', async () => {
      process.env.WORKER_OS_URL = `http://${HOST_GATEWAY_ALIAS}:4007`;

      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: '{"ok":true}' }],
          },
        }),
      });

      const result = await callWorker('os', 'listReminders', {});

      expect(fetchMock).toHaveBeenCalled();
      expect(result).toEqual({ ok: true });
    });

    it('should pass redirect: error in callWorker fetch', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          jsonrpc: '2.0',
          id: '123',
          result: {
            content: [{ type: 'text', text: '{}' }],
          },
        }),
      });

      await callWorker('gitlab', 'test', {});

      expect(fetchMock.mock.calls[0][1].redirect).toBe('error');
    });

    it('should pass redirect: error in isWorkerAvailable fetch', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
      });

      await isWorkerAvailable('gitlab');

      expect(fetchMock.mock.calls[0][1].redirect).toBe('error');
    });
  });

  describe('parseServiceError', () => {
    it('should extract GitBeaker cause.description', () => {
      const error = { cause: { description: 'Invalid parameter: ref' } };
      expect(parseServiceError(error, 'gitlab')).toBe('gitlab: Invalid parameter: ref');
    });

    it('should extract response.body.message', () => {
      const error = { response: { body: { message: 'Branch not found' } } };
      expect(parseServiceError(error, 'gitlab')).toBe('gitlab: Branch not found');
    });

    it('should extract response.body.error', () => {
      const error = { response: { body: { error: 'Invalid request' } } };
      expect(parseServiceError(error, 'slack')).toBe('slack: Invalid request');
    });

    it('should handle HTTP 404 status', () => {
      const error = { response: { status: 404 } };
      expect(parseServiceError(error, 'gitlab')).toBe('gitlab: Resource not found');
    });

    it('should handle HTTP 401 status', () => {
      const error = { response: { status: 401 } };
      expect(parseServiceError(error, 'gitlab')).toBe(
        'gitlab: Authentication failed - check token'
      );
    });

    it('should handle HTTP 403 status', () => {
      const error = { response: { status: 403 } };
      expect(parseServiceError(error, 'sharepoint')).toBe(
        'sharepoint: Permission denied - insufficient privileges'
      );
    });

    it('should handle HTTP 429 status', () => {
      const error = { response: { status: 429 } };
      expect(parseServiceError(error, 'gitlab')).toBe(
        'gitlab: Rate limit exceeded - try again later'
      );
    });

    it('should handle unknown HTTP status', () => {
      const error = { response: { status: 418 } };
      expect(parseServiceError(error, 'api')).toBe('api: HTTP error 418');
    });

    it('should handle ECONNREFUSED network error', () => {
      const error = { code: 'ECONNREFUSED' };
      expect(parseServiceError(error, 'slack')).toBe(
        'slack: Connection refused - service not reachable'
      );
    });

    it('should handle ETIMEDOUT network error', () => {
      const error = { code: 'ETIMEDOUT' };
      expect(parseServiceError(error, 'gitlab')).toBe(
        'gitlab: Connection timeout - service not responding'
      );
    });

    it('should handle ENOTFOUND network error', () => {
      const error = { code: 'ENOTFOUND' };
      expect(parseServiceError(error, 'redmine')).toBe('redmine: Host not found - check URL');
    });

    it('should handle object message (GitBeaker style)', () => {
      const error = new Error('ignored');
      (error as unknown as { message: object }).message = { error: 'API failed' };
      expect(parseServiceError(error, 'gitlab')).toBe('gitlab: {"error":"API failed"}');
    });

    it('should handle standard Error message', () => {
      const error = new Error('Something went wrong');
      expect(parseServiceError(error, 'api')).toBe('api: Something went wrong');
    });

    it('should work without service prefix', () => {
      const error = { message: 'test error' };
      expect(parseServiceError(error, '')).toBe('test error');
    });

    it('should handle primitive string error', () => {
      expect(parseServiceError('string error', 'service')).toBe('service: string error');
    });

    it('should handle primitive number error', () => {
      expect(parseServiceError(42, 'service')).toBe('service: 42');
    });

    it('should return "Unknown error" for empty object', () => {
      expect(parseServiceError({}, 'api')).toBe('api: Unknown error');
    });

    it('should prioritize cause.description over response.body', () => {
      const error = {
        cause: { description: 'Cause error' },
        response: { body: { message: 'Body error' } },
      };
      expect(parseServiceError(error, 'gitlab')).toBe('gitlab: Cause error');
    });

    it('should prioritize response.body.message over status code', () => {
      const error = {
        response: {
          status: 400,
          body: { message: 'Specific error message' },
        },
      };
      expect(parseServiceError(error, 'api')).toBe('api: Specific error message');
    });
  });

  describe('startup health check retry', () => {
    let fetchMock: ReturnType<typeof vi.fn>;
    let origEnabled: string | undefined;

    beforeEach(async () => {
      vi.useFakeTimers();
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;

      origEnabled = process.env.ENABLED_SERVICES;
      process.env.ENABLED_SERVICES = 'gitlab';
      process.env.WORKER_GITLAB_URL = 'http://mcp-gitlab:3004';
      const { resetServiceCaches } = await import('./tool-registry.js');
      resetServiceCaches();
    });

    afterEach(async () => {
      if (origEnabled === undefined) {
        delete process.env.ENABLED_SERVICES;
      } else {
        process.env.ENABLED_SERVICES = origEnabled;
      }
      delete process.env.WORKER_GITLAB_URL;
      const { resetServiceCaches } = await import('./tool-registry.js');
      resetServiceCaches();
      vi.useRealTimers();
      vi.restoreAllMocks();
    });

    it('retries startup health checks with backoff when worker is not ready', async () => {
      let callCount = 0;
      fetchMock.mockImplementation(() => {
        callCount++;
        if (callCount <= 6) return Promise.reject(new Error('Connection refused'));
        return Promise.resolve({
          ok: true,
          headers: new Headers({ 'content-type': 'application/json' }),
          json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
        });
      });

      const bridgesPromise = initializeAllBridges();
      for (let i = 0; i < STARTUP_HEALTH_RETRIES; i++) {
        await vi.advanceTimersByTimeAsync(STARTUP_RETRY_DELAYS_MS[i]);
      }
      await bridgesPromise;

      expect(fetchMock.mock.calls.length).toBe(7);
    });

    it('succeeds on first attempt without retrying', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
      });

      const bridgesPromise = initializeAllBridges();
      await vi.advanceTimersByTimeAsync(0);
      await bridgesPromise;

      expect(fetchMock.mock.calls.length).toBe(1);
      expect(fetchMock.mock.calls[0][0]).not.toContain('/health');
    });

    it('logs at info level (not warn) during startup retries', async () => {
      const consoleSpy = vi.spyOn(console, 'log').mockImplementation(() => {});
      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      fetchMock.mockRejectedValue(new Error('Connection refused'));

      const bridgesPromise = initializeAllBridges();
      for (let i = 0; i < STARTUP_HEALTH_RETRIES; i++) {
        await vi.advanceTimersByTimeAsync(STARTUP_RETRY_DELAYS_MS[i]);
      }
      await bridgesPromise;

      const retryLogs = consoleSpy.mock.calls
        .map((c) => c.join(' '))
        .filter((msg) => msg.includes('not ready, retrying'));
      expect(retryLogs.length).toBeGreaterThan(0);

      const startupWarns = warnSpy.mock.calls
        .map((c) => c.join(' '))
        .filter((msg) => msg.includes('Worker health check failed'));
      expect(startupWarns).toHaveLength(0);

      consoleSpy.mockRestore();
      warnSpy.mockRestore();
    });

    it('STARTUP_RETRY_DELAYS_MS has an entry for each retry index', () => {
      expect(STARTUP_RETRY_DELAYS_MS.length).toBeGreaterThanOrEqual(STARTUP_HEALTH_RETRIES);
    });

    it('seeds worker cache after startup checks', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
      });

      const bridgesPromise = initializeAllBridges();
      await vi.advanceTimersByTimeAsync(0);
      await bridgesPromise;

      const callsBefore = fetchMock.mock.calls.length;

      const available = await isWorkerAvailable('gitlab');
      expect(available).toBe(true);
      expect(fetchMock.mock.calls.length).toBe(callsBefore);
    });
  });

  describe('buildWorkerHeaders', () => {
    it('includes Content-Type, Accept, and MCP-Protocol-Version', () => {
      const headers = buildWorkerHeaders();
      expect(headers['Content-Type']).toBe('application/json');
      expect(headers['Accept']).toBe('application/json, text/event-stream');
      expect(headers['MCP-Protocol-Version']).toBe(LATEST_PROTOCOL_VERSION);
    });

    it('adds Authorization header when auth token is provided', () => {
      const headers = buildWorkerHeaders('my-token');
      expect(headers['Authorization']).toBe('Bearer my-token');
    });

    it('omits Authorization header when auth token is undefined', () => {
      const headers = buildWorkerHeaders(undefined);
      expect(headers).not.toHaveProperty('Authorization');
    });

    it('omits Authorization header when auth token is empty string', () => {
      const headers = buildWorkerHeaders('');
      expect(headers).not.toHaveProperty('Authorization');
    });
  });

  describe('parseResponse', () => {
    it('parses JSON content-type as JSON', async () => {
      const mockResponse = {
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0' as const, id: '1', result: { data: 'test' } }),
      } as unknown as Response;

      const result = await parseResponse(mockResponse);
      expect(result).toEqual({ jsonrpc: '2.0', id: '1', result: { data: 'test' } });
    });

    it('parses SSE content-type by extracting data: line', async () => {
      const sseText = 'event: message\ndata: {"jsonrpc":"2.0","id":"1","result":{"ok":true}}\n\n';
      const mockResponse = {
        headers: new Headers({ 'content-type': 'text/event-stream' }),
        text: async () => sseText,
      } as unknown as Response;

      const result = await parseResponse(mockResponse);
      expect(result).toEqual({ jsonrpc: '2.0', id: '1', result: { ok: true } });
    });

    it('throws when SSE response has no data: lines', async () => {
      const sseText = 'event: message\n: comment\n\n';
      const mockResponse = {
        headers: new Headers({ 'content-type': 'text/event-stream' }),
        text: async () => sseText,
      } as unknown as Response;

      await expect(parseResponse(mockResponse)).rejects.toThrow(
        'No JSON-RPC response in SSE stream'
      );
    });

    it('handles SSE with multiple data lines and returns the first', async () => {
      const sseText =
        'data: {"jsonrpc":"2.0","id":"1","result":{"first":true}}\ndata: {"jsonrpc":"2.0","id":"2","result":{"second":true}}\n';
      const mockResponse = {
        headers: new Headers({ 'content-type': 'text/event-stream' }),
        text: async () => sseText,
      } as unknown as Response;

      const result = await parseResponse(mockResponse);
      expect(result.result).toEqual({ first: true });
    });

    it('handles content-type with charset parameter', async () => {
      const mockResponse = {
        headers: new Headers({ 'content-type': 'application/json; charset=utf-8' }),
        json: async () => ({ jsonrpc: '2.0' as const, id: '1', result: {} }),
      } as unknown as Response;

      const result = await parseResponse(mockResponse);
      expect(result).toEqual({ jsonrpc: '2.0', id: '1', result: {} });
    });

    it('handles missing content-type header as JSON', async () => {
      const mockResponse = {
        headers: new Headers(),
        json: async () => ({ jsonrpc: '2.0' as const, id: '1', result: {} }),
      } as unknown as Response;

      const result = await parseResponse(mockResponse);
      expect(result).toEqual({ jsonrpc: '2.0', id: '1', result: {} });
    });

    it('skips empty data: lines in SSE', async () => {
      const sseText = 'data: \ndata: {"jsonrpc":"2.0","id":"1","result":{"ok":true}}\n';
      const mockResponse = {
        headers: new Headers({ 'content-type': 'text/event-stream' }),
        text: async () => sseText,
      } as unknown as Response;

      const result = await parseResponse(mockResponse);
      expect(result).toEqual({ jsonrpc: '2.0', id: '1', result: { ok: true } });
    });

    it('throws with context when JSON body is malformed', async () => {
      const mockResponse = {
        status: 200,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => {
          throw new SyntaxError('Unexpected token < in JSON at position 0');
        },
      } as unknown as Response;

      await expect(parseResponse(mockResponse)).rejects.toThrow(
        /Failed to parse JSON response \(status 200\)/
      );
    });

    it('throws with context when SSE data line contains invalid JSON', async () => {
      const sseText = 'data: not-valid-json\n';
      const mockResponse = {
        status: 200,
        headers: new Headers({ 'content-type': 'text/event-stream' }),
        text: async () => sseText,
      } as unknown as Response;

      await expect(parseResponse(mockResponse)).rejects.toThrow(
        /Failed to parse SSE JSON-RPC response \(status 200\)/
      );
    });

    it('includes response status in JSON parse error message', async () => {
      const mockResponse = {
        status: 502,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => {
          throw new SyntaxError('Unexpected end of JSON input');
        },
      } as unknown as Response;

      await expect(parseResponse(mockResponse)).rejects.toThrow('status 502');
    });

    it('includes data preview in SSE parse error message', async () => {
      const sseText = 'data: <html>Bad Gateway</html>\n';
      const mockResponse = {
        status: 502,
        headers: new Headers({ 'content-type': 'text/event-stream' }),
        text: async () => sseText,
      } as unknown as Response;

      await expect(parseResponse(mockResponse)).rejects.toThrow('Data: "<html>Bad Gateway</html>"');
    });
  });

  describe('MCP ping health check', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('returns true when ping succeeds', async () => {
      fetchMock.mockResolvedValue({
        ok: true,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({ jsonrpc: '2.0', id: '1', result: {} }),
      });

      const result = await isWorkerAvailable('gitlab');
      expect(result).toBe(true);

      expect(fetchMock).toHaveBeenCalledTimes(1);
      const body = JSON.parse(fetchMock.mock.calls[0][1].body);
      expect(body.method).toBe('ping');
    });

    it('logs warning when ping fails before falling back to /health', async () => {
      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});

      let callCount = 0;
      fetchMock.mockImplementation(() => {
        callCount++;
        if (callCount === 1) {
          return Promise.reject(new Error('Connection error'));
        }
        return Promise.resolve({ ok: true });
      });

      const result = await isWorkerAvailable('gitlab');
      expect(result).toBe(true);

      const pingWarns = warnSpy.mock.calls
        .map((c) => c.join(' '))
        .filter((msg) => msg.includes('MCP ping failed for gitlab'));
      expect(pingWarns).toHaveLength(1);
      expect(pingWarns[0]).toContain('Connection error');

      warnSpy.mockRestore();
    });

    it('falls back to /health when ping fails, returns true if /health succeeds', async () => {
      let callCount = 0;
      fetchMock.mockImplementation(() => {
        callCount++;
        if (callCount === 1) {
          return Promise.reject(new Error('Connection error'));
        }
        return Promise.resolve({ ok: true });
      });

      const result = await isWorkerAvailable('gitlab');
      expect(result).toBe(true);

      expect(fetchMock).toHaveBeenCalledTimes(2);
      const secondUrl = fetchMock.mock.calls[1][0] as string;
      expect(secondUrl).toContain('/health');
    });

    it('returns false when both ping and /health fail', async () => {
      fetchMock.mockRejectedValue(new Error('Connection refused'));

      const result = await isWorkerAvailable('gitlab');
      expect(result).toBe(false);

      expect(fetchMock).toHaveBeenCalledTimes(2);
    });

    it('falls back to /health when ping returns JSON-RPC error', async () => {
      let callCount = 0;
      fetchMock.mockImplementation(() => {
        callCount++;
        if (callCount === 1) {
          return Promise.resolve({
            ok: true,
            headers: new Headers({ 'content-type': 'application/json' }),
            json: async () => ({
              jsonrpc: '2.0',
              id: '1',
              error: { code: -32601, message: 'Method not found' },
            }),
          });
        }
        return Promise.resolve({ ok: true });
      });

      const result = await isWorkerAvailable('gitlab');
      expect(result).toBe(true);
      expect(fetchMock).toHaveBeenCalledTimes(2);
    });

    it('initialises session when ping returns "not initialized" (Attempt 2)', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body?: string }) => {
        callCount++;
        const body = options.body ? JSON.parse(options.body) : {};

        if (callCount === 1 && body.method === 'ping') {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({ 'content-type': 'application/json' }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              error: { code: -32600, message: 'Server not initialized' },
            }),
          });
        }
        if (callCount === 2 && body.method === 'initialize') {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({
              'content-type': 'application/json',
              'Mcp-Session-Id': 'health-sess',
            }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: {
                protocolVersion: '2025-11-25',
                capabilities: {},
                serverInfo: { name: 'test', version: '1' },
              },
            }),
            text: async () =>
              JSON.stringify({
                jsonrpc: '2.0',
                id: body.id,
                result: {
                  protocolVersion: '2025-11-25',
                  capabilities: {},
                  serverInfo: { name: 'test', version: '1' },
                },
              }),
          });
        }
        if (callCount === 3 && body.method === 'notifications/initialized') {
          return Promise.resolve({
            ok: true,
            status: 202,
            headers: new Headers(),
            text: async () => '',
          });
        }
        if (callCount === 4 && body.method === 'ping') {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({ 'content-type': 'application/json' }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: {},
            }),
          });
        }
        return Promise.reject(new Error(`Unexpected call #${callCount}: ${body.method}`));
      });

      clearWorkerCache();
      const available = await isWorkerAvailable('gitlab');
      expect(available).toBe(true);
      expect(callCount).toBe(4);
    });
  });

  describe('classifyHealthError via MCP ping error codes', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('classifies ENOTFOUND errors (DNS_ERROR) from ping failures', async () => {
      const dnsError = Object.assign(new Error('getaddrinfo ENOTFOUND mcp-slack'), {
        code: 'ENOTFOUND',
      });
      fetchMock.mockRejectedValue(dnsError);

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('DNS_ERROR'))).toBe(true);
      warnSpy.mockRestore();
    });

    it('classifies ECONNREFUSED errors (CONNECTION_REFUSED) from ping failures', async () => {
      const connError = Object.assign(new Error('connect ECONNREFUSED 127.0.0.1:3001'), {
        code: 'ECONNREFUSED',
      });
      fetchMock.mockRejectedValue(connError);

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('CONNECTION_REFUSED'))).toBe(true);
      warnSpy.mockRestore();
    });

    it('returns error code as-is for unknown error codes', async () => {
      const customError = Object.assign(new Error('custom error'), { code: 'ECUSTOM' });
      fetchMock.mockRejectedValue(customError);

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('ECUSTOM'))).toBe(true);
      warnSpy.mockRestore();
    });
  });

  describe('performMcpInitialize error paths', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      _clearWorkerSessionCacheForTesting();
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      _clearWorkerSessionCacheForTesting();
      vi.restoreAllMocks();
    });

    it('returns null when notifications/initialized is rejected (!ok response)', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body: string }) => {
        callCount++;
        const body = JSON.parse(options.body ?? '{}');

        if (callCount === 1) {
          return Promise.resolve({
            ok: false,
            status: 400,
            headers: new Headers({ 'content-type': 'text/plain' }),
            text: async () => 'Server not initialized',
          });
        }
        if (callCount === 2 && body.method === 'initialize') {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({
              'content-type': 'application/json',
              'Mcp-Session-Id': 'sess-abc',
            }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: {
                protocolVersion: '2025-11-25',
                capabilities: {},
                serverInfo: { name: 'test', version: '1' },
              },
            }),
            text: async () =>
              JSON.stringify({
                jsonrpc: '2.0',
                id: body.id,
                result: {
                  protocolVersion: '2025-11-25',
                  capabilities: {},
                  serverInfo: { name: 'test', version: '1' },
                },
              }),
          });
        }
        if (callCount === 3 && body.method === 'notifications/initialized') {
          return Promise.resolve({
            ok: false,
            status: 500,
            headers: new Headers(),
            text: async () => 'Internal Server Error',
          });
        }
        return Promise.reject(new Error(`Unexpected call #${callCount}: ${body.method}`));
      });

      const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});

      await expect(callWorker('gitlab', 'test_tool', {})).rejects.toThrow(
        'Worker gitlab: initialize handshake failed'
      );

      const errorCalls = errorSpy.mock.calls.map((c) => c.join(' '));
      expect(errorCalls.some((m) => m.includes('notifications/initialized rejected'))).toBe(true);

      errorSpy.mockRestore();
    });

    it('returns null when initialize fetch throws (network error during handshake)', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body: string }) => {
        callCount++;
        const body = JSON.parse(options.body ?? '{}');

        if (callCount === 1) {
          return Promise.resolve({
            ok: false,
            status: 400,
            headers: new Headers({ 'content-type': 'text/plain' }),
            text: async () => 'Server not initialized',
          });
        }
        if (callCount === 2 && body.method === 'initialize') {
          return Promise.reject(new Error('network error during initialize'));
        }
        return Promise.reject(new Error(`Unexpected call #${callCount}: ${body.method}`));
      });

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});

      await expect(callWorker('gitlab', 'test_tool', {})).rejects.toThrow(
        'Worker gitlab: initialize handshake failed'
      );

      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('initialize handshake failed'))).toBe(true);

      warnSpy.mockRestore();
    });
  });

  describe('callWorker non-session 400/404 responses', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      _clearWorkerSessionCacheForTesting();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      _clearWorkerSessionCacheForTesting();
      vi.restoreAllMocks();
    });

    it('throws when 400 response body does not match session-issue patterns (line 724)', async () => {
      fetchMock.mockResolvedValue({
        ok: false,
        status: 400,
        headers: new Headers({ 'content-type': 'text/plain' }),
        text: async () => 'Bad Request: invalid parameters',
      });

      await expect(callWorker('gitlab', 'test_tool', {})).rejects.toThrow(
        'Worker gitlab returned 400: Bad Request: invalid parameters'
      );
    });

    it('throws when 404 response body does not contain session or not-found keywords', async () => {
      fetchMock.mockResolvedValue({
        ok: false,
        status: 404,
        headers: new Headers({ 'content-type': 'text/plain' }),
        text: async () => 'endpoint unavailable',
      });

      await expect(callWorker('gitlab', 'test_tool', {})).rejects.toThrow(
        'Worker gitlab returned 404:'
      );
    });
  });

  describe('classifyHealthError non-Error and AbortError/TLS paths', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    it('classifies a thrown non-Error value as UNKNOWN', async () => {
      fetchMock.mockRejectedValue('plain string error');

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('UNKNOWN'))).toBe(true);
      warnSpy.mockRestore();
    });

    it('classifies AbortError (name=AbortError) as TIMEOUT', async () => {
      const abortError = new Error('The operation was aborted');
      abortError.name = 'AbortError';
      fetchMock.mockRejectedValue(abortError);

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('TIMEOUT'))).toBe(true);
      warnSpy.mockRestore();
    });

    it('classifies TLS error messages as TLS_ERROR', async () => {
      const tlsError = new Error('TLS handshake failed');
      fetchMock.mockRejectedValue(tlsError);

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('TLS_ERROR'))).toBe(true);
      warnSpy.mockRestore();
    });

    it('classifies SSL error messages as TLS_ERROR', async () => {
      const sslError = new Error('SSL certificate verification failed');
      fetchMock.mockRejectedValue(sslError);

      const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const result = await isWorkerAvailable('slack');

      expect(result).toBe(false);
      const warnCalls = warnSpy.mock.calls.map((c) => c.join(' '));
      expect(warnCalls.some((m) => m.includes('TLS_ERROR'))).toBe(true);
      warnSpy.mockRestore();
    });
  });

  describe('performMcpInitialize result.error and notifResponse.text() error paths', () => {
    let fetchMock: ReturnType<typeof vi.fn>;

    beforeEach(() => {
      _clearWorkerSessionCacheForTesting();
      clearWorkerCache();
      fetchMock = vi.fn();
      global.fetch = fetchMock as unknown as typeof fetch;
    });

    afterEach(() => {
      _clearWorkerSessionCacheForTesting();
      vi.restoreAllMocks();
    });

    it('returns null when initialize response contains a JSON-RPC error field', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body: string }) => {
        callCount++;
        const body = JSON.parse(options.body ?? '{}');

        if (callCount === 1) {
          return Promise.resolve({
            ok: false,
            status: 400,
            headers: new Headers({ 'content-type': 'text/plain' }),
            text: async () => 'Server not initialized',
          });
        }
        if (callCount === 2 && body.method === 'initialize') {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({ 'content-type': 'application/json' }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              error: { code: -32600, message: 'Invalid Request' },
            }),
            text: async () =>
              JSON.stringify({
                jsonrpc: '2.0',
                id: body.id,
                error: { code: -32600, message: 'Invalid Request' },
              }),
          });
        }
        return Promise.reject(new Error(`Unexpected call #${callCount}`));
      });

      await expect(callWorker('gitlab', 'test_tool', {})).rejects.toThrow(
        'Worker gitlab: initialize handshake failed'
      );
      expect(callCount).toBe(2);
    });

    it('swallows notifResponse.text() rejection gracefully', async () => {
      let callCount = 0;
      fetchMock.mockImplementation((_url: string, options: { body: string }) => {
        callCount++;
        const body = JSON.parse(options.body ?? '{}');

        if (callCount === 1) {
          return Promise.resolve({
            ok: false,
            status: 400,
            headers: new Headers({ 'content-type': 'text/plain' }),
            text: async () => 'Server not initialized',
          });
        }
        if (callCount === 2 && body.method === 'initialize') {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({
              'content-type': 'application/json',
              'Mcp-Session-Id': 'sess-drain-test',
            }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: {
                protocolVersion: '2025-11-25',
                capabilities: {},
                serverInfo: { name: 'test', version: '1' },
              },
            }),
            text: async () =>
              JSON.stringify({
                jsonrpc: '2.0',
                id: body.id,
                result: {
                  protocolVersion: '2025-11-25',
                  capabilities: {},
                  serverInfo: { name: 'test', version: '1' },
                },
              }),
          });
        }
        if (callCount === 3 && body.method === 'notifications/initialized') {
          return Promise.resolve({
            ok: true,
            status: 202,
            headers: new Headers(),
            text: async () => {
              throw new Error('body drain failed');
            },
          });
        }
        if (callCount === 4) {
          return Promise.resolve({
            ok: true,
            status: 200,
            headers: new Headers({ 'content-type': 'application/json' }),
            json: async () => ({
              jsonrpc: '2.0',
              id: body.id,
              result: { content: [{ type: 'text', text: '{"ok":true}' }] },
            }),
          });
        }
        return Promise.reject(new Error(`Unexpected call #${callCount}`));
      });

      const result = await callWorker('gitlab', 'test_tool', {});
      expect(result).toEqual({ ok: true });
      expect(callCount).toBe(4);
    });
  });
});
