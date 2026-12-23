/**
 * Comprehensive tests for Redmine API Client
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { inspect } from 'node:util';
import { withSetupGuidance } from '@speedwave/mcp-shared';
import axios, { AxiosError } from 'axios';
import {
  RedmineClient,
  initializeRedmineClient,
  ProjectScopeError,
  isRetryable,
} from './client.js';
import type {
  RedmineConfig,
  RedmineIssue,
  RedmineTimeEntry,
  RedmineJournal,
  RedmineUser,
  RedmineProjectConfig,
} from './client.js';
import fs from 'fs/promises';

vi.mock('axios');
const mockedAxios = vi.mocked(axios, true);

vi.mock('fs/promises');
const mockedFs = vi.mocked(fs, true);

const CONSOLE_METHODS = ['log', 'info', 'warn', 'error', 'debug'] as const;

function spyOnConsole(): () => string {
  const spies = CONSOLE_METHODS.map((m) => vi.spyOn(console, m).mockImplementation(() => {}));
  return () =>
    inspect(
      spies.map((s) => s.mock.calls),
      { depth: 8 }
    );
}

describe('RedmineClient', () => {
  let client: RedmineClient;
  let mockAxiosInstance: any;
  let config: RedmineConfig;
  let mockInterceptors: any;

  beforeEach(() => {
    mockInterceptors = {
      response: {
        use: vi.fn(),
      },
    };

    mockAxiosInstance = {
      get: vi.fn(),
      post: vi.fn(),
      put: vi.fn(),
      delete: vi.fn(),
      interceptors: mockInterceptors,
    };

    mockedAxios.create = vi.fn().mockReturnValue(mockAxiosInstance);

    config = {
      url: 'https://redmine.example.com',
      apiKey: 'test-api-key-123',
    };

    client = new RedmineClient(config);
  });

  afterEach(() => {
    vi.clearAllMocks();
  });

  describe('constructor', () => {
    it('should create axios instance with correct config', () => {
      expect(mockedAxios.create).toHaveBeenCalledWith({
        baseURL: 'https://redmine.example.com',
        timeout: 30000,
        maxRedirects: 0,
        headers: {
          'X-Redmine-API-Key': 'test-api-key-123',
          'Content-Type': 'application/json',
        },
      });
    });

    it('should disable redirects so the API key is never leaked cross-origin', () => {
      const createArg = (mockedAxios.create as any).mock.calls[0][0];
      expect(createArg.maxRedirects).toBe(0);
    });

    it('should store config and mappings from projectConfig', () => {
      const projectConfig: RedmineProjectConfig = {
        host_url: 'https://redmine.example.com',
        mappings: {
          status_new: 1,
          status_in_progress: 2,
          priority_high: 3,
        },
      };

      const clientWithMappings = new RedmineClient(config, projectConfig);
      expect(clientWithMappings.getMappings()).toEqual(projectConfig.mappings);
    });

    it('should setup retry interceptor', () => {
      expect(mockInterceptors.response.use).toHaveBeenCalled();
    });
  });

  describe('isRetryable', () => {
    const err = (method: string, status?: number): AxiosError =>
      ({
        config: { method },
        response: status === undefined ? undefined : { status },
      }) as unknown as AxiosError;

    it('retries idempotent GET/HEAD on 5xx, 429, and network errors', () => {
      expect(isRetryable(err('get', 503))).toBe(true);
      expect(isRetryable(err('head', 500))).toBe(true);
      expect(isRetryable(err('get', 429))).toBe(true);
      expect(isRetryable(err('get', undefined))).toBe(true);
    });

    it('never retries non-idempotent POST/PUT/DELETE (avoids duplicate mutations)', () => {
      for (const m of ['post', 'put', 'delete', 'patch']) {
        expect(isRetryable(err(m, 503))).toBe(false);
        expect(isRetryable(err(m, 429))).toBe(false);
        expect(isRetryable(err(m, undefined))).toBe(false);
      }
    });

    it('does not retry idempotent reads on non-transient statuses', () => {
      expect(isRetryable(err('get', 400))).toBe(false);
      expect(isRetryable(err('get', 404))).toBe(false);
      expect(isRetryable(err('get', 401))).toBe(false);
    });

    it('never retries redirect responses, which teach a host_url fix instead', () => {
      for (const status of [301, 302, 303, 307, 308]) {
        expect(isRetryable(err('get', status))).toBe(false);
        expect(isRetryable(err('head', status))).toBe(false);
      }
    });
  });

  describe('getMappings', () => {
    it('should return empty mappings when none provided', () => {
      expect(client.getMappings()).toEqual({});
    });

    it('should return provided mappings', () => {
      const projectConfig: RedmineProjectConfig = {
        host_url: 'https://redmine.example.com',
        mappings: {
          status_new: 1,
          tracker_bug: 2,
        },
      };
      const clientWithMappings = new RedmineClient(config, projectConfig);
      expect(clientWithMappings.getMappings()).toEqual(projectConfig.mappings);
    });
  });

  describe('getConfig', () => {
    it('should return config with URL from constructor', async () => {
      const result = await client.getConfig();
      expect(result.url).toBe('https://redmine.example.com');
    });

    it('should return config with project info from projectConfig', async () => {
      const projectConfig: RedmineProjectConfig = {
        host_url: 'https://redmine.example.com',
        project_id: 'test-project',
        project_name: 'Test Project',
      };
      const clientWithProject = new RedmineClient(config, projectConfig);

      const result = await clientWithProject.getConfig();
      expect(result.project_id).toBe('test-project');
      expect(result.project_name).toBe('Test Project');
      expect(result.url).toBe('https://redmine.example.com');
    });

    it('should handle missing project config', async () => {
      const result = await client.getConfig();
      expect(result.project_id).toBeUndefined();
      expect(result.project_name).toBeUndefined();
      expect(result.url).toBe('https://redmine.example.com');
    });
  });

  describe('listIssues', () => {
    it('should fetch issues with default parameters', async () => {
      const mockResponse = {
        data: {
          issues: [
            {
              id: 1,
              subject: 'Test Issue',
              project: { id: 1, name: 'Test Project' },
            },
          ],
          total_count: 1,
        },
      };

      mockAxiosInstance.get.mockResolvedValue(mockResponse);

      const result = await client.listIssues();

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
        params: {
          limit: 25,
          offset: 0,
        },
      });
      expect(result).toEqual(mockResponse.data);
    });

    it('should fetch issues with custom parameters', async () => {
      const mockResponse = {
        data: {
          issues: [],
          total_count: 0,
        },
      };

      mockAxiosInstance.get.mockResolvedValue(mockResponse);

      await client.listIssues({
        project_id: 'test-project',
        assigned_to_id: 123,
        status_id: 'open',
        parent_id: 456,
        limit: 50,
        offset: 100,
      });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
        params: {
          limit: 50,
          offset: 100,
          project_id: 'test-project',
          assigned_to_id: 123,
          status_id: 'open',
          parent_id: 456,
        },
      });
    });

    it('should handle pagination', async () => {
      const mockResponse = {
        data: {
          issues: Array(25).fill({ id: 1, subject: 'Test' }),
          total_count: 100,
        },
      };

      mockAxiosInstance.get.mockResolvedValue(mockResponse);

      const result = await client.listIssues({ limit: 25, offset: 50 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
        params: {
          limit: 25,
          offset: 50,
        },
      });
      expect(result.issues).toHaveLength(25);
      expect(result.total_count).toBe(100);
    });

    it('should default the limit to 25 when omitted', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { issues: [], total_count: 0 } });

      await client.listIssues({});

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
        params: {
          limit: 25,
          offset: 0,
        },
      });
    });

    it('should send the tracker, priority and target version filters', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { issues: [], total_count: 0 } });

      await client.listIssues({ tracker_id: 1, priority_id: 3, fixed_version_id: 87 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
        params: { limit: 25, offset: 0, tracker_id: 1, priority_id: 3, fixed_version_id: 87 },
      });
    });

    it('sends the filters of the issue field table as query parameters', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { issues: [], total_count: 0 } });

      await client.listIssues({
        project_id: 'my-project',
        category_id: '!*',
        due_date: '<=2026-11-30',
        cf: { '1': '2.4' },
      });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
        params: {
          limit: 25,
          offset: 0,
          project_id: 'my-project',
          category_id: '!*',
          due_date: '<=2026-11-30',
          cf_1: '2.4',
        },
      });
    });

    it('should clamp an oversized limit down to 100', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { issues: [], total_count: 0 } });

      await client.listIssues({ limit: 999999 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
        params: {
          limit: 100,
          offset: 0,
        },
      });
    });
  });

  describe('showIssue', () => {
    it('should fetch single issue without journals', async () => {
      const mockIssue: Partial<RedmineIssue> = {
        id: 1,
        subject: 'Test Issue',
        project: { id: 1, name: 'Test Project' },
        tracker: { id: 1, name: 'Bug' },
        status: { id: 1, name: 'New' },
        priority: { id: 2, name: 'Normal' },
        author: { id: 1, name: 'Test User' },
        created_on: '2024-01-01T00:00:00Z',
        updated_on: '2024-01-01T00:00:00Z',
      };

      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: mockIssue },
      });

      const result = await client.showIssue(1);

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: {},
      });
      expect(result).toEqual(mockIssue);
    });

    it('should fetch single issue with journals', async () => {
      const mockIssue: Partial<RedmineIssue> = {
        id: 1,
        subject: 'Test Issue',
        journals: [
          {
            id: 1,
            user: { id: 1, name: 'Test User' },
            notes: 'Test note',
            created_on: '2024-01-01T00:00:00Z',
            details: [],
          },
        ],
      };

      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: mockIssue },
      });

      const result = await client.showIssue(1, { include: ['journals'] });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: { include: 'journals' },
      });
      expect(result.journals).toHaveLength(1);
    });

    it('should fetch issue with multiple includes', async () => {
      const mockIssue: Partial<RedmineIssue> = {
        id: 1,
        subject: 'Test Issue',
        journals: [
          { id: 1, user: { id: 1, name: 'Test User' }, notes: '', created_on: '', details: [] },
        ],
        children: [{ id: 2, subject: 'Child Issue' }],
        relations: [{ id: 1, issue_id: 1, issue_to_id: 3, relation_type: 'relates' }],
      };

      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: mockIssue },
      });

      const result = await client.showIssue(1, { include: ['journals', 'children', 'relations'] });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: { include: 'journals,children,relations' },
      });
      expect(result.journals).toHaveLength(1);
      expect(result.children).toHaveLength(1);
      expect(result.relations).toHaveLength(1);
    });

    it('should not send include param when array is empty', async () => {
      const mockIssue: Partial<RedmineIssue> = {
        id: 1,
        subject: 'Test Issue',
      };

      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: mockIssue },
      });

      await client.showIssue(1, { include: [] });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: {},
      });
    });

    it('should handle undefined include the same as omitted', async () => {
      const mockIssue: Partial<RedmineIssue> = {
        id: 1,
        subject: 'Test Issue',
      };

      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: mockIssue },
      });

      await client.showIssue(1, { include: undefined });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: {},
      });
    });

    it('should support all valid Redmine include values', async () => {
      const allIncludes = [
        'journals',
        'attachments',
        'relations',
        'children',
        'watchers',
        'changesets',
      ];

      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: { id: 1, subject: 'Test' } },
      });

      await client.showIssue(1, { include: allIncludes });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: { include: 'journals,attachments,relations,children,watchers,changesets' },
      });
    });
  });

  describe('searchIssues', () => {
    it('should search issues with query', async () => {
      const mockResponse = {
        data: {
          results: [{ id: 1, title: 'Test Result' }],
          total_count: 1,
        },
      };

      mockAxiosInstance.get.mockResolvedValue(mockResponse);

      const result = await client.searchIssues('test query');

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/search.json', {
        params: {
          q: 'test query',
          issues: 1,
          limit: 25,
        },
      });
      expect(result).toEqual(mockResponse.data);
    });

    it('should search issues with project scope', async () => {
      const mockResponse = {
        data: {
          results: [],
          total_count: 0,
        },
      };

      mockAxiosInstance.get.mockResolvedValue(mockResponse);

      await client.searchIssues('bug', { project_id: 'my-project', limit: 10 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/search.json', {
        params: {
          q: 'bug',
          issues: 1,
          limit: 10,
          scope: 'project:my-project',
        },
      });
    });

    it('should clamp an oversized limit down to 100', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { results: [], total_count: 0 } });

      await client.searchIssues('bug', { limit: 999999 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/search.json', {
        params: { q: 'bug', issues: 1, limit: 100 },
      });
    });

    it('should default the limit to 25 when 0', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { results: [], total_count: 0 } });

      await client.searchIssues('bug', { limit: 0 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/search.json', {
        params: { q: 'bug', issues: 1, limit: 25 },
      });
    });
  });

  describe('createIssue', () => {
    const created = { id: 1, subject: 'New Issue', project: { id: 1, name: 'Test Project' } };

    it('posts the payload as it is and returns the issue read back after the write', async () => {
      const readBack = { ...created, done_ratio: 20 };
      mockAxiosInstance.post.mockResolvedValue({ data: { issue: created } });
      mockAxiosInstance.get.mockResolvedValue({ data: { issue: readBack } });

      const payload = {
        project_id: 'test-project',
        subject: 'New Issue',
        done_ratio: 20,
        custom_fields: [{ id: 1, value: '2.4' }],
      };
      const result = await client.createIssue(payload);

      expect(mockAxiosInstance.post).toHaveBeenCalledWith('/issues.json', { issue: payload });
      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', { params: {} });
      expect(result).toEqual(readBack);
    });

    it('reads watchers back when watcher_user_ids was sent', async () => {
      mockAxiosInstance.post.mockResolvedValue({ data: { issue: created } });
      mockAxiosInstance.get.mockResolvedValue({ data: { issue: created } });

      await client.createIssue({ project_id: 'p', subject: 's', watcher_user_ids: [1739] });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: { include: 'watchers' },
      });
    });

    it('says the issue exists and must not be created again when reading it back fails', async () => {
      mockAxiosInstance.post.mockResolvedValue({ data: { issue: created } });
      mockAxiosInstance.get.mockRejectedValue(new Error('read failed'));

      const failure = client.createIssue({ project_id: 'p', subject: 's' });

      await expect(failure).rejects.toThrow('Issue 1 was created, but reading it back failed');
      await expect(failure).rejects.toThrow('do not create it again');
    });

    it('propagates the error Redmine returns for the create request', async () => {
      const rejection = new Error('Unprocessable Entity');
      mockAxiosInstance.post.mockRejectedValue(rejection);

      await expect(client.createIssue({ project_id: 'p', subject: 's' })).rejects.toBe(rejection);
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });
  });

  describe('updateIssue', () => {
    const mockUpdatedIssue = {
      id: 1,
      subject: 'Updated Subject',
      status: { id: 2, name: 'In Progress' },
      assigned_to: { id: 5, name: 'Test User' },
      project: { id: 1, name: 'Test Project' },
    };

    it('puts the payload as it is and returns the issue read back after the write', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });
      mockAxiosInstance.get.mockResolvedValue({ data: { issue: mockUpdatedIssue } });

      const payload = { subject: 'Updated Subject', due_date: null, done_ratio: 50 };
      const result = await client.updateIssue(1, payload);

      expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/1.json', { issue: payload });
      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', { params: {} });
      expect(result).toEqual(mockUpdatedIssue);
    });

    it('returns the issue as Redmine holds it, even when the change did not apply', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });
      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: { ...mockUpdatedIssue, assigned_to: undefined } },
      });

      const result = await client.updateIssue(123, { assigned_to_id: 5 });

      expect(result.assigned_to).toBeUndefined();
    });

    it('moves an issue to another project', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });
      mockAxiosInstance.get.mockResolvedValue({
        data: { issue: { ...mockUpdatedIssue, id: 123, project: { id: 2, name: 'app' } } },
      });

      const result = await client.updateIssue(123, { project_id: 'app' });

      expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/123.json', {
        issue: { project_id: 'app' },
      });
      expect(result.project.name).toBe('app');
    });

    it('throws and sends nothing when the payload is empty', async () => {
      await expect(client.updateIssue(5, {})).rejects.toThrow(
        'Nothing to update on issue 5: no field was given, so no request was sent to Redmine.'
      );
      expect(mockAxiosInstance.put).not.toHaveBeenCalled();
    });

    it('rejects an issue id that would climb out of the /issues/ path', async () => {
      await expect(client.updateIssue('..' as unknown as number, { subject: 'x' })).rejects.toThrow(
        'Invalid identifier ".."'
      );
      expect(mockAxiosInstance.put).not.toHaveBeenCalled();
    });

    it('says the issue was updated and must not be updated again when reading it back fails', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });
      mockAxiosInstance.get.mockRejectedValue(new Error('read failed'));

      const failure = client.updateIssue(1, { notes: 'n' });

      await expect(failure).rejects.toThrow('Issue 1 was updated, but reading it back failed');
      await expect(failure).rejects.toThrow('do not repeat the update');
    });

    it('propagates the 422 Redmine returns for a version the issue cannot use', async () => {
      const rejection = Object.assign(new Error('Unprocessable Entity'), {
        isAxiosError: true,
        response: { status: 422, data: { errors: ['Target version is not included in the list'] } },
      });
      mockAxiosInstance.put.mockRejectedValue(rejection);

      await expect(client.updateIssue(83432, { fixed_version_id: 999999 })).rejects.toBe(rejection);
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });
  });

  describe('commentIssue', () => {
    it('should add comment to issue', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });

      await client.commentIssue(1, 'This is a comment');

      expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/1.json', {
        issue: { notes: 'This is a comment' },
      });
    });

    it('should sanitize comment', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });

      await client.commentIssue(1, '<embed src="malicious">Good comment');

      const call = mockAxiosInstance.put.mock.calls[0];
      expect(call[1].issue.notes).not.toContain('<embed>');
      expect(call[1].issue.notes).toContain('Good comment');
    });
  });

  describe('listTimeEntries', () => {
    it('should fetch time entries with default parameters', async () => {
      const mockResponse = {
        data: {
          time_entries: [
            {
              id: 1,
              hours: 4.5,
              project: { id: 1, name: 'Test' },
            },
          ],
          total_count: 1,
        },
      };

      mockAxiosInstance.get.mockResolvedValue(mockResponse);

      const result = await client.listTimeEntries();

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
        params: { limit: 25 },
      });
      expect(result).toEqual(mockResponse.data);
    });

    it('should fetch time entries with all filters', async () => {
      const mockResponse = {
        data: {
          time_entries: [],
          total_count: 0,
        },
      };

      mockAxiosInstance.get.mockResolvedValue(mockResponse);

      await client.listTimeEntries({
        issue_id: 123,
        project_id: 'test-project',
        user_id: 456,
        from: '2024-01-01',
        to: '2024-01-31',
        limit: 50,
      });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
        params: {
          limit: 50,
          issue_id: 123,
          user_id: 456,
          from: '2024-01-01',
          to: '2024-01-31',
        },
      });
    });

    it("should pass user_id: 'me' through to the API verbatim", async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { time_entries: [], total_count: 0 } });

      await client.listTimeEntries({ user_id: 'me' });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
        params: { limit: 25, user_id: 'me' },
      });
    });

    it('should clamp an oversized limit down to 100', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { time_entries: [], total_count: 0 } });

      await client.listTimeEntries({ limit: 999999 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
        params: { limit: 100 },
      });
    });

    it('should default the limit to 25 when 0', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { time_entries: [], total_count: 0 } });

      await client.listTimeEntries({ limit: 0 });

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
        params: { limit: 25 },
      });
    });
  });

  describe('createTimeEntry', () => {
    it('should create time entry with required fields', async () => {
      const mockTimeEntry: Partial<RedmineTimeEntry> = {
        id: 1,
        hours: 4.5,
      };

      mockAxiosInstance.post.mockResolvedValue({
        data: { time_entry: mockTimeEntry },
      });

      const result = await client.createTimeEntry({ hours: 4.5 });

      expect(mockAxiosInstance.post).toHaveBeenCalledWith('/time_entries.json', {
        time_entry: { hours: 4.5 },
      });
      expect(result).toEqual(mockTimeEntry);
    });

    it('should create time entry with all optional fields', async () => {
      const mockTimeEntry: Partial<RedmineTimeEntry> = {
        id: 1,
        hours: 8,
      };

      mockAxiosInstance.post.mockResolvedValue({
        data: { time_entry: mockTimeEntry },
      });

      await client.createTimeEntry({
        issue_id: 123,
        project_id: 'test-project',
        hours: 8,
        activity_id: 9,
        comments: 'Development work',
        spent_on: '2024-01-15',
      });

      expect(mockAxiosInstance.post).toHaveBeenCalledWith('/time_entries.json', {
        time_entry: {
          issue_id: 123,
          hours: 8,
          activity_id: 9,
          comments: 'Development work',
          spent_on: '2024-01-15',
        },
      });
    });
  });

  describe('updateTimeEntry', () => {
    it('should update time entry fields', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });

      await client.updateTimeEntry(1, {
        hours: 6,
        activity_id: 5,
        comments: 'Updated comments',
      });

      expect(mockAxiosInstance.put).toHaveBeenCalledWith('/time_entries/1.json', {
        time_entry: {
          hours: 6,
          activity_id: 5,
          comments: 'Updated comments',
        },
      });
    });

    it('should handle zero and empty values', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });

      await client.updateTimeEntry(1, {
        hours: 0,
        comments: '',
      });

      const call = mockAxiosInstance.put.mock.calls[0];
      expect(call[1].time_entry).toHaveProperty('hours', 0);
      expect(call[1].time_entry).toHaveProperty('comments', '');
    });
  });

  describe('listJournals', () => {
    it('should fetch journals for an issue', async () => {
      const mockJournals: RedmineJournal[] = [
        {
          id: 1,
          user: { id: 1, name: 'Test User' },
          notes: 'Journal note',
          created_on: '2024-01-01T00:00:00Z',
          details: [],
        },
      ];

      mockAxiosInstance.get.mockResolvedValue({
        data: {
          issue: {
            id: 1,
            journals: mockJournals,
          },
        },
      });

      const result = await client.listJournals(1);

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/1.json', {
        params: { include: 'journals' },
      });
      expect(result).toEqual(mockJournals);
    });

    it('should return empty array when no journals', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {
          issue: {
            id: 1,
          },
        },
      });

      const result = await client.listJournals(1);
      expect(result).toEqual([]);
    });
  });

  describe('updateJournal', () => {
    it('should update journal notes', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });

      await client.updateJournal(1, 2, 'Updated notes');

      expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/1/journals/2.json', {
        journal: { notes: 'Updated notes' },
      });
    });

    it('should sanitize journal notes', async () => {
      mockAxiosInstance.put.mockResolvedValue({ data: {} });

      await client.updateJournal(1, 2, 'javascript:alert("xss")Good notes');

      const call = mockAxiosInstance.put.mock.calls[0];
      expect(call[1].journal.notes).not.toContain('javascript:');
      expect(call[1].journal.notes).toContain('Good notes');
    });
  });

  describe('deleteJournal', () => {
    it('should delete journal', async () => {
      mockAxiosInstance.delete.mockResolvedValue({ data: {} });

      await client.deleteJournal(1, 2);

      expect(mockAxiosInstance.delete).toHaveBeenCalledWith('/issues/1/journals/2.json');
    });
  });

  describe('getCurrentUser', () => {
    it('should fetch current user', async () => {
      const mockUser: RedmineUser = {
        id: 1,
        login: 'testuser',
        firstname: 'Test',
        lastname: 'User',
        mail: 'test@example.com',
        created_on: '2024-01-01T00:00:00Z',
        updated_on: '2024-01-01T00:00:00Z',
      };

      mockAxiosInstance.get.mockResolvedValue({
        data: { user: mockUser },
      });

      const result = await client.getCurrentUser();

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/users/current.json');
      expect(result).toEqual(mockUser);
    });

    it("drops the account's API key and every other non-profile field Redmine returns to the owner", async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {
          user: {
            id: 1454,
            login: 'kacper.lotowski',
            admin: false,
            firstname: 'Kacper',
            lastname: 'Lotowski',
            mail: 'kacper@example.com',
            created_on: '2024-01-01T00:00:00Z',
            updated_on: '2024-02-01T00:00:00Z',
            last_login_on: '2026-09-23T08:00:00Z',
            passwd_changed_on: '2025-01-01T00:00:00Z',
            twofa_scheme: 'totp',
            api_key: 'owner-only-key-sentinel',
            status: 1,
            custom_fields: [{ id: 3, name: 'Team', value: 'Auditor' }],
            memberships: [{ id: 9, project: { id: 1972, name: 'Auditor' }, roles: [] }],
          },
        },
      });

      const result = await client.getCurrentUser();

      expect(result).toEqual({
        id: 1454,
        login: 'kacper.lotowski',
        firstname: 'Kacper',
        lastname: 'Lotowski',
        mail: 'kacper@example.com',
        created_on: '2024-01-01T00:00:00Z',
        updated_on: '2024-02-01T00:00:00Z',
      });
      expect(JSON.stringify(result)).not.toContain('owner-only-key-sentinel');
    });

    it('omits profile fields Redmine did not send instead of emitting undefined keys', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: { user: { id: 7, login: 'hidden-mail', api_key: 'secret' } },
      });

      const result = await client.getCurrentUser();

      expect(Object.keys(result)).toEqual(['id', 'login']);
    });

    it('resolves "me" from the projected profile', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: { user: { id: 1454, login: 'kacper', api_key: 'secret' } },
      });

      await expect(client.resolveUser('me')).resolves.toBe(1454);
    });
  });

  describe('listUsers', () => {
    it("drops security fields from an admin's user listing", async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {
          users: [
            {
              id: 1,
              login: 'user1',
              admin: true,
              firstname: 'User',
              lastname: 'One',
              mail: 'one@example.com',
              created_on: '2024-01-01T00:00:00Z',
              updated_on: '2024-01-01T00:00:00Z',
              last_login_on: '2026-09-23T08:00:00Z',
              passwd_changed_on: '2025-01-01T00:00:00Z',
              twofa_scheme: 'totp',
              status: 1,
              auth_source: { id: 1, name: 'LDAP' },
            },
          ],
        },
      });

      const result = await client.listUsers();

      expect(result).toEqual([
        {
          id: 1,
          login: 'user1',
          firstname: 'User',
          lastname: 'One',
          mail: 'one@example.com',
          created_on: '2024-01-01T00:00:00Z',
          updated_on: '2024-01-01T00:00:00Z',
        },
      ]);
    });

    it('returns id and name for user memberships and skips group memberships', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {
          memberships: [
            { id: 1, project: { id: 2, name: 'p' }, user: { id: 10, name: 'Ala Kot' }, roles: [] },
            { id: 2, project: { id: 2, name: 'p' }, group: { id: 20, name: 'Devs' }, roles: [] },
          ],
        },
      });

      const result = await client.listUsers('p');

      expect(result).toEqual([{ id: 10, name: 'Ala Kot' }]);
    });

    it('should fetch all users when no project specified', async () => {
      const mockUsers: RedmineUser[] = [
        {
          id: 1,
          login: 'user1',
          firstname: 'User',
          lastname: 'One',
          created_on: '2024-01-01T00:00:00Z',
          updated_on: '2024-01-01T00:00:00Z',
        },
      ];

      mockAxiosInstance.get.mockResolvedValue({
        data: { users: mockUsers },
      });

      const result = await client.listUsers();

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/users.json');
      expect(result).toEqual(mockUsers);
    });

    it('should fetch project members when project specified', async () => {
      const mockMemberships = [
        {
          user: {
            id: 1,
            login: 'user1',
            firstname: 'User',
            lastname: 'One',
          },
        },
        {
          user: {
            id: 2,
            login: 'user2',
            firstname: 'User',
            lastname: 'Two',
          },
        },
      ];

      mockAxiosInstance.get.mockResolvedValue({
        data: { memberships: mockMemberships },
      });

      const result = await client.listUsers('test-project');

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/test-project/memberships.json');
      expect(result).toHaveLength(2);
      expect(result[0].id).toBe(1);
      expect(result[1].id).toBe(2);
    });
  });

  describe('listVersions', () => {
    const version = {
      id: 87,
      project: { id: 1972, name: 'Auditor' },
      name: '[W10] Week 10',
      description: '',
      status: 'open',
      due_date: '2026-03-06',
      sharing: 'none',
      created_on: '2026-02-20T09:00:00Z',
      updated_on: '2026-02-20T09:00:00Z',
    };

    it("returns the project's versions and Redmine's total", async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { versions: [version], total_count: 1 } });

      const result = await client.listVersions('auditor-rpe');

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/auditor-rpe/versions.json');
      expect(result).toEqual({ versions: [version], total_count: 1 });
    });

    it('keeps a version shared from another project', async () => {
      const shared = { ...version, id: 12, project: { id: 1, name: 'Company' }, sharing: 'system' };
      mockAxiosInstance.get.mockResolvedValue({ data: { versions: [shared], total_count: 1 } });

      const result = await client.listVersions('auditor-rpe');

      expect(result.versions[0].project).toEqual({ id: 1, name: 'Company' });
    });

    it('counts the versions when Redmine sends no total_count', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { versions: [version, version] } });

      const result = await client.listVersions('auditor-rpe');

      expect(result.total_count).toBe(2);
    });

    it('returns an empty list when the project has no versions key', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: {} });

      const result = await client.listVersions('auditor-rpe');

      expect(result).toEqual({ versions: [], total_count: 0 });
    });

    it('encodes the project identifier as a single path segment', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { versions: [], total_count: 0 } });

      await client.listVersions('../users/current');

      expect(mockAxiosInstance.get).toHaveBeenCalledWith(
        '/projects/..%2Fusers%2Fcurrent/versions.json'
      );
    });

    it.each(['.', '..', ''])('refuses the dot or empty segment %j', async (projectId) => {
      await expect(client.listVersions(projectId)).rejects.toThrow('Invalid identifier');
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });

    it('propagates a 404 for an unknown project', async () => {
      const notFound = Object.assign(new Error('Not Found'), {
        isAxiosError: true,
        response: { status: 404, data: {} },
      });
      mockAxiosInstance.get.mockRejectedValue(notFound);

      await expect(client.listVersions('missing')).rejects.toBe(notFound);
    });
  });

  describe('categories', () => {
    const category = {
      id: 5,
      project: { id: 3, name: 'My project' },
      name: 'Backend',
      assigned_to: { id: 7, name: 'Jan Kowalski' },
    };

    const httpError = (status: number, data: unknown = {}) =>
      Object.assign(new Error(`HTTP ${status}`), {
        isAxiosError: true,
        response: { status, data },
      });

    beforeEach(() => {
      vi.spyOn(axios, 'isAxiosError').mockImplementation(
        (error) => (error as { isAxiosError?: boolean })?.isAxiosError === true
      );
    });

    describe('listCategories', () => {
      it("returns the project's categories and Redmine's total", async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { issue_categories: [category], total_count: 1 },
        });

        const result = await client.listCategories('my-project');

        expect(mockAxiosInstance.get).toHaveBeenCalledWith(
          '/projects/my-project/issue_categories.json'
        );
        expect(result).toEqual({ categories: [category], total_count: 1 });
      });

      it('counts the categories when Redmine sends no total_count', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { issue_categories: [category, category] },
        });

        const result = await client.listCategories(3);

        expect(result.total_count).toBe(2);
      });

      it('returns an empty list when the project has no issue_categories key', async () => {
        mockAxiosInstance.get.mockResolvedValue({ data: {} });

        const result = await client.listCategories('my-project');

        expect(result).toEqual({ categories: [], total_count: 0 });
      });

      it('encodes the project identifier as a single path segment', async () => {
        mockAxiosInstance.get.mockResolvedValue({ data: {} });

        await client.listCategories('../users/current');

        expect(mockAxiosInstance.get).toHaveBeenCalledWith(
          '/projects/..%2Fusers%2Fcurrent/issue_categories.json'
        );
      });

      it.each(['.', '..', ''])('refuses the dot or empty segment %j', async (projectId) => {
        await expect(client.listCategories(projectId)).rejects.toThrow('Invalid identifier');
        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
      });

      it('propagates a 404 for an unknown project', async () => {
        const notFound = httpError(404);
        mockAxiosInstance.get.mockRejectedValue(notFound);

        await expect(client.listCategories('missing')).rejects.toBe(notFound);
      });
    });

    describe('showCategory', () => {
      it('returns the category by its ID alone', async () => {
        mockAxiosInstance.get.mockResolvedValue({ data: { issue_category: category } });

        const result = await client.showCategory(5);

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issue_categories/5.json');
        expect(result).toEqual(category);
      });

      it('does not check the category project against the configured one', async () => {
        const scopedClient = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: 'other-project',
        });
        mockAxiosInstance.get.mockResolvedValue({ data: { issue_category: category } });

        await scopedClient.showCategory(5);

        expect(mockAxiosInstance.get).toHaveBeenCalledTimes(1);
        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issue_categories/5.json');
      });

      it('refuses an ID that would climb out of the /issue_categories/ path', async () => {
        await expect(client.showCategory('..' as unknown as number)).rejects.toThrow(
          'Invalid identifier ".."'
        );
        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
      });
    });

    describe('createCategory', () => {
      it('posts the name and the default assignee and returns the created category', async () => {
        mockAxiosInstance.post.mockResolvedValue({ data: { issue_category: category } });

        const result = await client.createCategory('my-project', {
          name: 'Backend',
          assigned_to_id: 7,
        });

        expect(mockAxiosInstance.post).toHaveBeenCalledWith(
          '/projects/my-project/issue_categories.json',
          { issue_category: { name: 'Backend', assigned_to_id: 7 } }
        );
        expect(result).toEqual(category);
      });

      it('leaves the assignee out of the payload when it is not given', async () => {
        mockAxiosInstance.post.mockResolvedValue({ data: { issue_category: category } });

        await client.createCategory(3, { name: 'Backend' });

        expect(mockAxiosInstance.post).toHaveBeenCalledWith('/projects/3/issue_categories.json', {
          issue_category: { name: 'Backend' },
        });
      });

      it('refuses a dot segment as the project', async () => {
        await expect(client.createCategory('..', { name: 'x' })).rejects.toThrow(
          'Invalid identifier'
        );
        expect(mockAxiosInstance.post).not.toHaveBeenCalled();
      });

      it('names the manage_categories permission on a 403', async () => {
        mockAxiosInstance.post.mockRejectedValue(httpError(403));

        await expect(client.createCategory('my-project', { name: 'x' })).rejects.toThrow(
          'Manage issue categories" (manage_categories)'
        );
      });

      it('propagates a 422 for a duplicate name unchanged', async () => {
        const rejection = httpError(422, { errors: ['Name has already been taken'] });
        mockAxiosInstance.post.mockRejectedValue(rejection);

        await expect(client.createCategory('my-project', { name: 'Backend' })).rejects.toBe(
          rejection
        );
      });
    });

    describe('updateCategory', () => {
      it('puts only the fields given', async () => {
        mockAxiosInstance.put.mockResolvedValue({ data: '' });

        await client.updateCategory(5, { name: 'API' });

        expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issue_categories/5.json', {
          issue_category: { name: 'API' },
        });
      });

      it('sends a null assignee to clear the default assignee', async () => {
        mockAxiosInstance.put.mockResolvedValue({ data: '' });

        await client.updateCategory(5, { name: 'API', assigned_to_id: null });

        expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issue_categories/5.json', {
          issue_category: { name: 'API', assigned_to_id: null },
        });
      });

      it('sends nothing and throws when no field is given', async () => {
        await expect(client.updateCategory(5, {})).rejects.toThrow(
          'Nothing to update on category 5'
        );
        expect(mockAxiosInstance.put).not.toHaveBeenCalled();
      });

      it('does not check the category project against the configured one', async () => {
        const scopedClient = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: 'other-project',
        });
        mockAxiosInstance.put.mockResolvedValue({ data: '' });

        await scopedClient.updateCategory(5, { name: 'API' });

        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
        expect(mockAxiosInstance.put).toHaveBeenCalledTimes(1);
      });

      it('names the manage_categories permission on a 403', async () => {
        mockAxiosInstance.put.mockRejectedValue(httpError(403));

        await expect(client.updateCategory(5, { name: 'API' })).rejects.toThrow(
          'Manage issue categories" (manage_categories)'
        );
      });

      it('propagates a 404 for an unknown category unchanged', async () => {
        const notFound = httpError(404);
        mockAxiosInstance.put.mockRejectedValue(notFound);

        await expect(client.updateCategory(999, { name: 'API' })).rejects.toBe(notFound);
      });
    });

    describe('deleteCategory', () => {
      it('deletes without a reassignment when none is given', async () => {
        mockAxiosInstance.delete.mockResolvedValue({ data: '' });

        await client.deleteCategory(5);

        expect(mockAxiosInstance.delete).toHaveBeenCalledWith('/issue_categories/5.json', {
          params: {},
        });
      });

      it('sends reassign_to_id as a query parameter', async () => {
        mockAxiosInstance.delete.mockResolvedValue({ data: '' });

        await client.deleteCategory(5, 6);

        expect(mockAxiosInstance.delete).toHaveBeenCalledWith('/issue_categories/5.json', {
          params: { reassign_to_id: 6 },
        });
      });

      it('does not check the category project against the configured one', async () => {
        const scopedClient = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: 'other-project',
        });
        mockAxiosInstance.delete.mockResolvedValue({ data: '' });

        await scopedClient.deleteCategory(5);

        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
        expect(mockAxiosInstance.delete).toHaveBeenCalledTimes(1);
      });

      it('names the manage_categories permission on a 403', async () => {
        mockAxiosInstance.delete.mockRejectedValue(httpError(403));

        await expect(client.deleteCategory(5)).rejects.toThrow(
          'Manage issue categories" (manage_categories)'
        );
      });

      it('propagates any other failure unchanged', async () => {
        const failure = new Error('socket hang up');
        mockAxiosInstance.delete.mockRejectedValue(failure);

        await expect(client.deleteCategory(5)).rejects.toBe(failure);
      });
    });
  });

  describe('resolveUser', () => {
    it.each(['', '   ', undefined, null])(
      'returns null for the empty identifier %j instead of listing every user',
      async (identifier) => {
        await expect(client.resolveUser(identifier as unknown as string)).resolves.toBeNull();
        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
      }
    );

    it('resolves a numeric identifier passed as a JSON number without a lookup', async () => {
      await expect(client.resolveUser(1454)).resolves.toBe(1454);
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });

    it('trims the identifier before resolving it', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { user: { id: 496, login: 'sj' } } });

      await expect(client.resolveUser('  me  ')).resolves.toBe(496);
    });

    it('should resolve "me" to current user id', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {
          user: {
            id: 123,
            login: 'currentuser',
          },
        },
      });

      const result = await client.resolveUser('me');

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/users/current.json');
      expect(result).toBe(123);
    });

    it('should resolve numeric string to number', async () => {
      const result = await client.resolveUser('456');
      expect(result).toBe(456);
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });

    it('should search for user by name', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {
          users: [
            {
              id: 789,
              login: 'johndoe',
              firstname: 'John',
              lastname: 'Doe',
            },
          ],
        },
      });

      const result = await client.resolveUser('John Doe');

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/users.json', {
        params: { name: 'John Doe' },
      });
      expect(result).toBe(789);
    });

    it('should return null when user not found', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: { users: [] },
      });

      const result = await client.resolveUser('nonexistent');
      expect(result).toBeNull();
    });

    it('should return null when users array is missing', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {},
      });

      const result = await client.resolveUser('nonexistent');
      expect(result).toBeNull();
    });
  });

  describe('listRelations', () => {
    it('should list relations for an issue', async () => {
      const mockRelations = [
        { id: 1, issue_id: 100, issue_to_id: 101, relation_type: 'blocks' },
        { id: 2, issue_id: 100, issue_to_id: 102, relation_type: 'relates' },
      ];

      mockAxiosInstance.get.mockResolvedValue({
        data: { relations: mockRelations },
      });

      const result = await client.listRelations(100);

      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues/100/relations.json');
      expect(result.relations).toHaveLength(2);
      expect(result.relations[0].relation_type).toBe('blocks');
    });

    it('should return empty array when no relations exist', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: { relations: [] },
      });

      const result = await client.listRelations(999);

      expect(result.relations).toEqual([]);
    });

    it('should handle missing relations array in response', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: {},
      });

      const result = await client.listRelations(999);

      expect(result.relations).toEqual([]);
    });
  });

  describe('createRelation', () => {
    it('should create relation with minimal params', async () => {
      const mockRelation = {
        id: 1,
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'relates',
      };

      mockAxiosInstance.post.mockResolvedValue({
        data: { relation: mockRelation },
      });

      const result = await client.createRelation({
        issue_id: 100,
        issue_to_id: 101,
      });

      expect(mockAxiosInstance.post).toHaveBeenCalledWith('/issues/100/relations.json', {
        relation: { issue_to_id: 101 },
      });
      expect(result.relation.id).toBe(1);
    });

    it('should create relation with type', async () => {
      const mockRelation = {
        id: 2,
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'blocks',
      };

      mockAxiosInstance.post.mockResolvedValue({
        data: { relation: mockRelation },
      });

      const result = await client.createRelation({
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'blocks',
      });

      expect(mockAxiosInstance.post).toHaveBeenCalledWith('/issues/100/relations.json', {
        relation: { issue_to_id: 101, relation_type: 'blocks' },
      });
      expect(result.relation.relation_type).toBe('blocks');
    });

    it('should create relation with type and delay', async () => {
      const mockRelation = {
        id: 3,
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'precedes',
        delay: 3,
      };

      mockAxiosInstance.post.mockResolvedValue({
        data: { relation: mockRelation },
      });

      const result = await client.createRelation({
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'precedes',
        delay: 3,
      });

      expect(mockAxiosInstance.post).toHaveBeenCalledWith('/issues/100/relations.json', {
        relation: { issue_to_id: 101, relation_type: 'precedes', delay: 3 },
      });
      expect(result.relation.delay).toBe(3);
    });

    it('should handle zero delay', async () => {
      const mockRelation = {
        id: 4,
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'precedes',
        delay: 0,
      };

      mockAxiosInstance.post.mockResolvedValue({
        data: { relation: mockRelation },
      });

      await client.createRelation({
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'precedes',
        delay: 0,
      });

      const call = mockAxiosInstance.post.mock.calls[0];
      expect(call[1].relation).toHaveProperty('delay', 0);
    });
  });

  describe('deleteRelation', () => {
    it('should delete relation by id', async () => {
      mockAxiosInstance.delete.mockResolvedValue({ status: 204 });

      await client.deleteRelation(123);

      expect(mockAxiosInstance.delete).toHaveBeenCalledWith('/relations/123.json');
    });
  });

  describe('listRelations - error handling', () => {
    it('should throw when issue does not exist (404)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Request failed with status code 404',
      };
      mockAxiosInstance.get.mockRejectedValue(axiosError);

      await expect(client.listRelations(99999)).rejects.toBeDefined();
    });

    it('should throw on permission denied (403)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 403, data: {} },
        message: 'Request failed with status code 403',
      };
      mockAxiosInstance.get.mockRejectedValue(axiosError);

      await expect(client.listRelations(100)).rejects.toBeDefined();
    });

    it('should throw on authentication failure (401)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 401, data: {} },
        message: 'Request failed with status code 401',
      };
      mockAxiosInstance.get.mockRejectedValue(axiosError);

      await expect(client.listRelations(100)).rejects.toBeDefined();
    });

    it('should throw on network error', async () => {
      const networkError = new Error('Network Error');
      mockAxiosInstance.get.mockRejectedValue(networkError);

      await expect(client.listRelations(100)).rejects.toThrow('Network Error');
    });
  });

  describe('createRelation - error handling', () => {
    it('should throw on duplicate relation (422)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 422, data: { errors: ['Relation already exists'] } },
        message: 'Request failed with status code 422',
      };
      mockAxiosInstance.post.mockRejectedValue(axiosError);

      await expect(
        client.createRelation({
          issue_id: 100,
          issue_to_id: 101,
        })
      ).rejects.toBeDefined();
    });

    it('should throw when creating self-referential relation', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 422, data: { errors: ['Cannot relate to itself'] } },
        message: 'Request failed with status code 422',
      };
      mockAxiosInstance.post.mockRejectedValue(axiosError);

      await expect(
        client.createRelation({
          issue_id: 100,
          issue_to_id: 100,
        })
      ).rejects.toBeDefined();
    });

    it('should throw when issue not found (404)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Request failed with status code 404',
      };
      mockAxiosInstance.post.mockRejectedValue(axiosError);

      await expect(
        client.createRelation({
          issue_id: 99999,
          issue_to_id: 100,
        })
      ).rejects.toBeDefined();
    });

    it('should throw on permission denied (403)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 403, data: {} },
        message: 'Request failed with status code 403',
      };
      mockAxiosInstance.post.mockRejectedValue(axiosError);

      await expect(
        client.createRelation({
          issue_id: 100,
          issue_to_id: 101,
          relation_type: 'blocks',
        })
      ).rejects.toBeDefined();
    });

    it('should throw on network error', async () => {
      const networkError = new Error('Network Error');
      mockAxiosInstance.post.mockRejectedValue(networkError);

      await expect(
        client.createRelation({
          issue_id: 100,
          issue_to_id: 101,
        })
      ).rejects.toThrow('Network Error');
    });

    it('should handle negative delay', async () => {
      const mockRelation = {
        id: 1,
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'precedes',
        delay: -1,
      };

      mockAxiosInstance.post.mockResolvedValue({
        data: { relation: mockRelation },
      });

      const result = await client.createRelation({
        issue_id: 100,
        issue_to_id: 101,
        relation_type: 'precedes',
        delay: -1,
      });

      expect(result.relation.delay).toBe(-1);
    });
  });

  describe('deleteRelation - error handling', () => {
    it('should throw when relation not found (404)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Request failed with status code 404',
      };
      mockAxiosInstance.delete.mockRejectedValue(axiosError);

      await expect(client.deleteRelation(99999)).rejects.toBeDefined();
    });

    it('should throw on permission denied (403)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 403, data: {} },
        message: 'Request failed with status code 403',
      };
      mockAxiosInstance.delete.mockRejectedValue(axiosError);

      await expect(client.deleteRelation(123)).rejects.toBeDefined();
    });

    it('should throw on authentication failure (401)', async () => {
      const axiosError = {
        isAxiosError: true,
        response: { status: 401, data: {} },
        message: 'Request failed with status code 401',
      };
      mockAxiosInstance.delete.mockRejectedValue(axiosError);

      await expect(client.deleteRelation(123)).rejects.toBeDefined();
    });

    it('should throw on network error', async () => {
      const networkError = new Error('Network Error');
      mockAxiosInstance.delete.mockRejectedValue(networkError);

      await expect(client.deleteRelation(123)).rejects.toThrow('Network Error');
    });
  });

  describe('formatError', () => {
    beforeEach(() => {
      vi.spyOn(axios, 'isAxiosError').mockReturnValue(true);
    });

    it('should format 401 authentication error', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 401,
          data: {},
        },
        message: 'Unauthorized',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Authentication failed');
      expect(result).toBe(withSetupGuidance('Authentication failed. Check your Redmine API key.'));
    });

    it('formats a 422 without a lookup hint when no mappable field is named', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Subject cannot be blank'] },
        },
        message: 'Request failed with status code 422',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Subject cannot be blank');
      expect(result).not.toContain('getMappings');
      expect(result).not.toContain('resolveUser');
    });

    it('should format 403 permission error', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 403,
          data: {},
        },
        message: 'Forbidden',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Permission denied');
    });

    it('should format 404 not found error', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 404,
          data: {},
        },
        message: 'Not Found',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Resource not found');
    });

    it('should include the entity identifier and a recovery hint in a 404 with context', () => {
      const error = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Not Found',
      } as AxiosError;

      const result = RedmineClient.formatError(error, { issue_id: 99999 });
      expect(result).toContain('issue_id=99999');
      expect(result).toContain('listIssueIds');
    });

    it('should give a distinct recovery hint per entity type on 404', () => {
      const error = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Not Found',
      } as AxiosError;

      expect(RedmineClient.formatError(error, { journal_id: 42 })).toContain('listJournals');
      expect(RedmineClient.formatError(error, { relation_id: 7 })).toContain('listRelations');
      expect(RedmineClient.formatError(error, { time_entry_id: 789 })).toContain('listTimeEntries');
      expect(RedmineClient.formatError(error, { project_id: 'my-project' })).toContain(
        'listProjectIds'
      );
    });

    it('should fall back to the generic 404 message for an unknown context key', () => {
      const error = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Not Found',
      } as AxiosError;

      const result = RedmineClient.formatError(error, { weird_key: 1 });
      expect(result).toContain('Resource not found in Redmine: weird_key=1.');
    });

    it('should give a hint for every key in a compound relation-style context', () => {
      const error = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Not Found',
      } as AxiosError;

      const result = RedmineClient.formatError(error, { issue_id: 5, issue_to_id: 9 });
      expect(result).toContain('issue_id=5, issue_to_id=9');
      expect(result).toContain('listIssueIds');
    });

    it('should name both identifiers and give both hints for a compound issue_id+journal_id context', () => {
      const error = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Not Found',
      } as AxiosError;

      const result = RedmineClient.formatError(error, { issue_id: 99999, journal_id: 42 });
      expect(result).toContain('issue_id=99999, journal_id=42');
      expect(result).toContain('listIssueIds');
      expect(result).toContain('listJournals');
    });

    it('does not append a getMappings hint for a custom field whose name merely contains "status"', () => {
      const error = {
        isAxiosError: true,
        response: { status: 422, data: { errors: ['Qa status is invalid'] } },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Qa status is invalid');
      expect(result).not.toContain('getMappings');
    });

    it('should format 422 validation error with details', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: {
            errors: ['Subject cannot be blank', 'Priority is invalid'],
          },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Validation error');
      expect(result).toContain('Subject cannot be blank');
    });

    it('should append a resolveUser hint when a 422 validation error names assigned_to', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Assigned to is invalid'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('resolveUser');
    });

    it('should append a listVersions hint when a 422 validation error names the target version', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Target version is not included in the list'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error, { issue_id: 83432 });
      expect(result).toBe(
        'Validation error: ["Target version is not included in the list"] (issue_id=83432). ' +
          'If the error is about the target version, call listVersions and pick a version whose status is open.'
      );
    });

    it('appends the listVersions hint in any language when the call sent fixed_version_id', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Wersja docelowa nie znajduje się na liście'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error, { issue_id: 83432, fixed_version_id: 86 });
      expect(result).toContain('(issue_id=83432, fixed_version_id=86)');
      expect(result).toContain('call listVersions and pick a version whose status is open');
    });

    it('keeps every hint when one 422 names both the target version and the tracker', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: {
            errors: ['Target version is not included in the list', 'Tracker is invalid'],
          },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('listVersions');
      expect(result).toContain('Call getMappings for valid values in this project.');
    });

    it('appends a listCategories hint when a 422 validation error names the category', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Category is not included in the list'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error, { issue_id: 83432 });
      expect(result).toBe(
        'Validation error: ["Category is not included in the list"] (issue_id=83432). ' +
          "If the error is about the category, call listCategories for the issue's project and pick one of its categories."
      );
    });

    it('keeps the listVersions and listCategories hints together', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Target version is not included in the list', 'Category is invalid'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('listVersions');
      expect(result).toContain('listCategories');
    });

    it('does not append a listCategories hint for a category name error', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Name has already been taken'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      expect(RedmineClient.formatError(error)).not.toContain('listCategories');
    });

    it('names listCategories when a category ID is not found', () => {
      const error = {
        isAxiosError: true,
        response: { status: 404, data: {} },
        message: 'Not Found',
      } as AxiosError;

      expect(RedmineClient.formatError(error, { category_id: 999 })).toBe(
        'Resource not found in Redmine: category_id=999. Verify the category ID with listCategories(project_id).'
      );
    });

    it('does not append a listVersions hint for a field that merely starts with "target version"', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Target versions note is too long'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      expect(RedmineClient.formatError(error)).not.toContain('listVersions');
    });

    it('should append a getMappings hint when a 422 validation error names status/priority/tracker/activity', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 422,
          data: { errors: ['Tracker is invalid'] },
        },
        message: 'Unprocessable Entity',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('getMappings');
    });

    it('should format generic HTTP error with status', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 500,
          data: {},
        },
        message: 'Internal Server Error',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('HTTP 500');
      expect(result).toContain('Internal Server Error');
    });

    it('should format network error', () => {
      const error = {
        isAxiosError: true,
        request: {},
        response: undefined,
        message: 'Network Error',
      } as any as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Network error');
      expect(result).toContain('Redmine URL');
    });

    it('should format errors with error details in response', () => {
      const error = {
        isAxiosError: true,
        response: {
          status: 400,
          data: {
            errors: { base: ['Invalid request'] },
          },
        },
        message: 'Bad Request',
      } as AxiosError;

      const result = RedmineClient.formatError(error);
      expect(result).toContain('Error:');
      expect(result).toContain('Invalid request');
    });

    it('should format non-axios errors', () => {
      vi.spyOn(axios, 'isAxiosError').mockReturnValue(false);
      const error = new Error('Generic error');
      const result = RedmineClient.formatError(error);
      expect(result).toBe('Generic error');
    });

    it('should handle errors without message', () => {
      vi.spyOn(axios, 'isAxiosError').mockReturnValue(false);
      const error = { toString: () => 'Error object' };
      const result = RedmineClient.formatError(error);
      expect(result).toBe('Unknown error');
    });
  });

  describe('retry interceptor', () => {
    it('should retry failed requests up to 3 times', async () => {
      const interceptorCall = mockInterceptors.response.use.mock.calls[0];
      const errorHandler = interceptorCall[1];

      const mockError = {
        config: {} as Record<string, unknown>,
        message: 'Network error',
      };

      void errorHandler(mockError);
      expect(mockError.config.__retryCount).toBe(1);

      mockError.config.__retryCount = 2;
      void errorHandler(mockError);
      expect(mockError.config.__retryCount).toBe(3);

      mockError.config.__retryCount = 3;
      await expect(errorHandler(mockError)).rejects.toEqual(mockError);
    });

    it('should not retry when config is missing', async () => {
      const interceptorCall = mockInterceptors.response.use.mock.calls[0];
      const errorHandler = interceptorCall[1];

      const mockError = {
        message: 'Network error',
      };

      await expect(errorHandler(mockError)).rejects.toEqual(mockError);
    });

    it('should set retry count and call axios instance on retry', async () => {
      const interceptorCall = mockInterceptors.response.use.mock.calls[0];
      const errorHandler = interceptorCall[1];

      const mockError = {
        config: { url: '/test' } as Record<string, unknown>,
        message: 'Network error',
      };

      void errorHandler(mockError);

      expect(mockError.config.__retryCount).toBe(1);
    });

    it('should pass response through the success handler', () => {
      const interceptorCall = mockInterceptors.response.use.mock.calls[0];
      const successHandler = interceptorCall[0];

      const mockResponse = { data: { issue: { id: 1 } }, status: 200 };
      const result = successHandler(mockResponse);

      expect(result).toBe(mockResponse);
    });

    it('should call axios instance with config on retry after delay', async () => {
      vi.useFakeTimers();

      const callableInstance = Object.assign(
        vi.fn().mockResolvedValue({ data: { retried: true } }),
        mockAxiosInstance
      );
      const newClient = new RedmineClient(config);
      (newClient as any).client = callableInstance;

      const newInterceptorCall =
        mockInterceptors.response.use.mock.calls[
          mockInterceptors.response.use.mock.calls.length - 1
        ];
      const newErrorHandler = newInterceptorCall[1];

      const mockError = {
        config: { url: '/test', __retryCount: 0 } as Record<string, unknown>,
        message: 'Network error',
      };

      const retryPromise = newErrorHandler(mockError);

      await vi.advanceTimersByTimeAsync(2001);

      await retryPromise;

      expect(callableInstance).toHaveBeenCalledWith(mockError.config);

      vi.useRealTimers();
    });
  });

  describe('redirect handling (maxRedirects: 0)', () => {
    /** Build a client for `url` and return the response-error interceptor it registered. */
    function errorHandlerFor(url: string): (error: unknown) => Promise<unknown> {
      void new RedmineClient({ url, apiKey: 'test-api-key-123' });
      const calls = mockInterceptors.response.use.mock.calls;
      return calls[calls.length - 1][1];
    }

    /** Build an Axios-like redirect error for the interceptor under test. */
    function redirectResponseError(status: number, headers: Record<string, string>) {
      return {
        config: { method: 'get' } as Record<string, unknown>,
        response: { status, headers },
        message: `Request failed with status code ${status}`,
      };
    }

    /** Run the handler and return its rejection reason. */
    async function rejectionOf(
      handler: (error: unknown) => Promise<unknown>,
      error: unknown
    ): Promise<Error> {
      return (await handler(error).then(
        () => {
          throw new Error('expected the interceptor to reject');
        },
        (e: unknown) => e
      )) as Error;
    }

    it('teaches the https origin when an http host_url answers a same-origin 301 to https', async () => {
      const handler = errorHandlerFor('http://redmine.example.com');
      const error = redirectResponseError(301, {
        location: 'https://redmine.example.com/issues.json',
      });

      const rejection = await rejectionOf(handler, error);

      expect(rejection).toBeInstanceOf(Error);
      expect(rejection.message).toContain('HTTP 301');
      expect(rejection.message).toContain('Redirects are not followed');
      expect(rejection.message).toContain('API key');
      expect(rejection.message).toContain('Update host_url to https://redmine.example.com.');
      expect(rejection.message).not.toContain('/issues.json');
    });

    it('names the www origin when the host answers 301 to its www. variant', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const error = redirectResponseError(301, { location: 'https://www.redmine.example.com/' });

      const rejection = await rejectionOf(handler, error);

      expect(rejection.message).toContain('Update host_url to https://www.redmine.example.com.');
    });

    it('names only the origin of a cross-origin redirect, never its path, query, or fragment', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const error = redirectResponseError(302, {
        location: 'https://sso.corp.example/login?next=%2Fissues#top',
      });

      const rejection = await rejectionOf(handler, error);

      expect(rejection.message).toContain('Update host_url to https://sso.corp.example.');
      expect(rejection.message).not.toContain('/login');
      expect(rejection.message).not.toContain('next=');
      expect(rejection.message).not.toContain('#top');
    });

    it('still explains the redirect clearly when the Location header is missing', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const error = redirectResponseError(302, {});

      const rejection = await rejectionOf(handler, error);

      expect(rejection).toBeInstanceOf(Error);
      expect(rejection.message).toContain('HTTP 302');
      expect(rejection.message).toContain('without a usable Location header');
      expect(rejection.message).toContain('update host_url');
      expect(rejection.message).not.toContain('undefined');
    });

    it('falls back to the missing-Location message when Location is unparseable', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const error = redirectResponseError(301, { location: 'http://' });

      const rejection = await rejectionOf(handler, error);

      expect(rejection.message).toContain('without a usable Location header');
      expect(rejection.message).not.toContain('Update host_url to');
    });

    it('resolves a relative Location against the configured base URL', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const error = redirectResponseError(303, { location: '/sso/login' });

      const rejection = await rejectionOf(handler, error);

      expect(rejection.message).toContain('Update host_url to https://redmine.example.com.');
      expect(rejection.message).not.toContain('/sso/login');
    });

    it('reads a capitalized Location header from a non-normalizing transport', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const error = redirectResponseError(307, { Location: 'https://new.redmine.example.com' });

      const rejection = await rejectionOf(handler, error);

      expect(rejection.message).toContain('Update host_url to https://new.redmine.example.com.');
    });

    it('rejects a redirect immediately without consuming idempotent retries', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const error = redirectResponseError(308, { location: 'https://elsewhere.example.com' });

      await expect(handler(error)).rejects.toThrow('Update host_url');
      expect(error.config.__retryCount).toBeUndefined();
    });

    it('passes a non-redirect error through unchanged', async () => {
      const handler = errorHandlerFor('https://redmine.example.com');
      const notFound = {
        config: { method: 'get' },
        response: { status: 404, headers: {} },
        message: 'Request failed with status code 404',
      };

      await expect(handler(notFound)).rejects.toBe(notFound);
    });

    it('leaves the non-redirect happy path unchanged', async () => {
      mockAxiosInstance.get.mockResolvedValue({ data: { issues: [], total_count: 0 } });

      const result = await client.listIssues();

      expect(result).toEqual({ issues: [], total_count: 0 });
      const successHandler = mockInterceptors.response.use.mock.calls[0][0];
      const response = { status: 200, data: { ok: true } };
      expect(successHandler(response)).toBe(response);
    });
  });

  describe('Project Scoping', () => {
    const scopedProjectConfig: RedmineProjectConfig = {
      host_url: 'https://redmine.example.com',
      project_id: 'my-project',
    };

    const scopedProject = {
      id: 42,
      identifier: 'my-project',
      name: 'My Project',
      status: 1,
      is_public: true,
      created_on: '2024-01-01T00:00:00Z',
      updated_on: '2024-01-01T00:00:00Z',
    };

    const inScopeIssue = {
      id: 1,
      subject: 'In-scope issue',
      project: { id: 42, name: 'My Project' },
      tracker: { id: 1, name: 'Bug' },
      status: { id: 1, name: 'New' },
      priority: { id: 2, name: 'Normal' },
      author: { id: 1, name: 'Test User' },
      created_on: '2024-01-01T00:00:00Z',
      updated_on: '2024-01-01T00:00:00Z',
    };

    const outOfScopeIssue = {
      id: 2,
      subject: 'Out-of-scope issue',
      project: { id: 99, name: 'Other Project' },
      tracker: { id: 1, name: 'Bug' },
      status: { id: 1, name: 'New' },
      priority: { id: 2, name: 'Normal' },
      author: { id: 1, name: 'Test User' },
      created_on: '2024-01-01T00:00:00Z',
      updated_on: '2024-01-01T00:00:00Z',
    };

    /** Route mockAxiosInstance.get by URL for scoped tests. */
    function setupScopedGetMock(overrides?: Record<string, any>) {
      mockAxiosInstance.get.mockImplementation((url: string) => {
        if (overrides?.[url] !== undefined) {
          const v = overrides[url];
          if (v instanceof Error) return Promise.reject(v);
          return Promise.resolve(v);
        }
        if (url === '/projects/my-project.json') {
          return Promise.resolve({ data: { project: scopedProject } });
        }
        if (url === `/issues/${inScopeIssue.id}.json`) {
          return Promise.resolve({ data: { issue: inScopeIssue } });
        }
        if (url === `/issues/${outOfScopeIssue.id}.json`) {
          return Promise.resolve({ data: { issue: outOfScopeIssue } });
        }
        return Promise.reject(new Error(`Unexpected GET ${url}`));
      });
    }

    describe('getProjectScope()', () => {
      it('should return null when projectConfig is null', () => {
        const c = new RedmineClient(config, null);
        expect(c.getProjectScope()).toBeNull();
      });

      it('should return null when projectConfig has no project_id', () => {
        const c = new RedmineClient(config, { host_url: 'https://redmine.example.com' });
        expect(c.getProjectScope()).toBeNull();
      });

      it('should return null when project_id is empty string', () => {
        const c = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: '',
        });
        expect(c.getProjectScope()).toBeNull();
      });

      it('should return null when project_id is whitespace-only', () => {
        const c = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: '   ',
        });
        expect(c.getProjectScope()).toBeNull();
      });

      it('should return trimmed project_id when set', () => {
        const c = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: ' my-project ',
        });
        expect(c.getProjectScope()).toBe('my-project');
      });
    });

    describe('_enforceProjectId() via listIssues()', () => {
      it('should throw ProjectScopeError when scoped and project_id mismatches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.listIssues({ project_id: 'other-project' })).rejects.toThrow(
          ProjectScopeError
        );
      });

      it('should pass through any project_id when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { issues: [], total_count: 0 },
        });

        await client.listIssues({ project_id: 'any-project' });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
          params: expect.objectContaining({ project_id: 'any-project' }),
        });
      });

      it('should force scope when scoped and project_id is undefined', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { issues: [], total_count: 0 },
        });

        await scopedClient.listIssues();

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
          params: expect.objectContaining({ project_id: 'my-project' }),
        });
      });

      it('should succeed when scoped and project_id matches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({ '/issues.json': { data: { issues: [], total_count: 0 } } });

        await scopedClient.listIssues({ project_id: 'my-project' });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
          params: expect.objectContaining({ project_id: 'my-project' }),
        });
      });
    });

    describe('scope resolution cache via showIssue()', () => {
      it('should cache the numeric ID after the first call', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await scopedClient.showIssue(1);

        expect(mockAxiosInstance.get).toHaveBeenCalledTimes(2);
        const firstCallUrls = mockAxiosInstance.get.mock.calls.map((c: any[]) => c[0]);
        expect(firstCallUrls).toContain('/projects/my-project.json');
        expect(firstCallUrls).toContain('/issues/1.json');

        mockAxiosInstance.get.mockClear();
        setupScopedGetMock();

        await scopedClient.showIssue(1);

        expect(mockAxiosInstance.get).toHaveBeenCalledTimes(1);
        expect(mockAxiosInstance.get.mock.calls[0][0]).toBe('/issues/1.json');
      });

      it('should throw ProjectScopeError when project returns 404', async () => {
        const scopedClient = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: 'nonexistent',
        });

        const axiosLikeError = Object.assign(new Error('Not Found'), {
          isAxiosError: true,
          response: { status: 404, statusText: 'Not Found', headers: {}, config: {}, data: {} },
        });
        vi.spyOn(axios, 'isAxiosError').mockReturnValue(true);

        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/nonexistent.json') {
            return Promise.reject(axiosLikeError);
          }
          if (url === '/issues/1.json') {
            return Promise.resolve({ data: { issue: inScopeIssue } });
          }
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.showIssue(1)).rejects.toThrow(ProjectScopeError);
        await expect(scopedClient.showIssue(1)).rejects.toThrow('not found');
      });

      it('should retry after rejection (cache cleared on failure)', async () => {
        const scopedClient = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: 'flaky',
        });

        const networkError = new Error('Network error');

        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/flaky.json') {
            return Promise.reject(networkError);
          }
          return Promise.resolve({
            data: { issue: { ...inScopeIssue, project: { id: 42, name: 'Flaky' } } },
          });
        });

        await expect(scopedClient.showIssue(1)).rejects.toThrow('Network error');

        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/flaky.json') {
            return Promise.resolve({
              data: { project: { id: 42, identifier: 'flaky', name: 'Flaky' } },
            });
          }
          return Promise.resolve({
            data: { issue: { ...inScopeIssue, project: { id: 42, name: 'Flaky' } } },
          });
        });

        const issue = await scopedClient.showIssue(1);
        expect(issue.project.id).toBe(42);
      });
    });

    describe('showProject() scoping', () => {
      it('should succeed when scoped and identifier matches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.showProject('my-project');
        expect(result.identifier).toBe('my-project');
      });

      it('should succeed when scoped and numeric ID resolves to matching identifier', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.showProject(42);
        expect(result.id).toBe(42);
      });

      it('should throw when scoped and numeric ID is another project', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.showProject(43)).rejects.toThrow(ProjectScopeError);
      });

      it('should throw when scoped and identifier is different', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.showProject('other-project')).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.get).not.toHaveBeenCalledWith(
          '/projects/other-project.json',
          expect.anything()
        );
      });

      it('should not match an identifier that differs only by case', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.showProject('My-Project')).rejects.toThrow(ProjectScopeError);
      });

      it('should return any project when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            project: {
              ...scopedProject,
              id: 99,
              identifier: 'any-project',
              name: 'Any Project',
            },
          },
        });

        const result = await client.showProject('any-project');
        expect(result.identifier).toBe('any-project');
      });

      it('should succeed when scope is a numeric string matching project.id', async () => {
        const numericScopeConfig: RedmineProjectConfig = {
          host_url: 'https://redmine.example.com',
          project_id: '42',
        };
        const numericScopeClient = new RedmineClient(config, numericScopeConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await numericScopeClient.showProject('42');
        expect(result.id).toBe(42);
      });

      it('should throw when scope is numeric string not matching project.id', async () => {
        const numericScopeConfig: RedmineProjectConfig = {
          host_url: 'https://redmine.example.com',
          project_id: '99',
        };
        const numericScopeClient = new RedmineClient(config, numericScopeConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        await expect(numericScopeClient.showProject('99')).rejects.toThrow(ProjectScopeError);
      });
    });

    describe('listProjects() scoping', () => {
      it('should return only configured project when scoped', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.listProjects();

        expect(result.projects).toHaveLength(1);
        expect(result.projects[0].identifier).toBe('my-project');
        expect(result.total_count).toBe(1);
      });

      it('should return project when scoped and status filter matches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: { ...scopedProject, status: 1 } },
        });

        const result = await scopedClient.listProjects({ status: 'active' });

        expect(result.projects).toHaveLength(1);
      });

      it('should return empty when scoped and status filter does not match', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: { ...scopedProject, status: 1 } },
        });

        const result = await scopedClient.listProjects({ status: 'closed' });

        expect(result.projects).toHaveLength(0);
        expect(result.total_count).toBe(0);
      });

      it('should still return single project when scoped with limit/offset', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.listProjects({ limit: 10, offset: 5 });

        expect(result.projects).toHaveLength(1);
        expect(result.total_count).toBe(1);
      });

      it('should call /projects.json when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            projects: [scopedProject],
            total_count: 1,
          },
        });

        await client.listProjects();

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects.json', {
          params: { limit: 100, offset: 0 },
        });
      });

      it('should filter projects by active status when unscoped', async () => {
        const activeProject = { ...scopedProject, status: 1 };
        const closedProject = {
          id: 99,
          identifier: 'closed-proj',
          name: 'Closed',
          status: 5,
          is_public: false,
          created_on: '2024-01-01T00:00:00Z',
          updated_on: '2024-01-01T00:00:00Z',
        };
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            projects: [activeProject, closedProject],
            total_count: 2,
          },
        });

        const result = await client.listProjects({ status: 'active' });

        expect(result.projects).toHaveLength(1);
        expect(result.projects[0].identifier).toBe('my-project');
      });

      it('should filter projects by closed status when unscoped', async () => {
        const activeProject = { ...scopedProject, status: 1 };
        const closedProject = {
          id: 99,
          identifier: 'closed-proj',
          name: 'Closed',
          status: 9,
          is_public: false,
          created_on: '2024-01-01T00:00:00Z',
          updated_on: '2024-01-01T00:00:00Z',
        };
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            projects: [activeProject, closedProject],
            total_count: 2,
          },
        });

        const result = await client.listProjects({ status: 'closed' });

        expect(result.projects).toHaveLength(1);
        expect(result.projects[0].identifier).toBe('closed-proj');
      });

      it('should return all projects when status is "all" unscoped', async () => {
        const projects = [
          scopedProject,
          { ...scopedProject, id: 99, identifier: 'other', status: 5 },
        ];
        mockAxiosInstance.get.mockResolvedValue({
          data: { projects, total_count: 2 },
        });

        const result = await client.listProjects({ status: 'all' });

        expect(result.projects).toHaveLength(2);
      });

      it('should pass custom limit and offset when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { projects: [], total_count: 0 },
        });

        await client.listProjects({ limit: 25, offset: 50 });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects.json', {
          params: { limit: 25, offset: 50 },
        });
      });

      it('should clamp an oversized limit down to 100 when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { projects: [], total_count: 0 },
        });

        await client.listProjects({ limit: 999999 });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects.json', {
          params: { limit: 100, offset: 0 },
        });
      });

      it('should default the limit to 100 when 0 and unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { projects: [], total_count: 0 },
        });

        await client.listProjects({ limit: 0 });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects.json', {
          params: { limit: 100, offset: 0 },
        });
      });
    });

    describe('showProject() include option', () => {
      it('should pass include param when options.include is non-empty', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        await client.showProject('my-project', { include: ['trackers', 'issue_categories'] });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project.json', {
          params: { include: 'trackers,issue_categories' },
        });
      });

      it('should not pass include param when options.include is empty array', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        await client.showProject('my-project', { include: [] });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project.json', {
          params: {},
        });
      });

      it('should not pass include param when no options provided', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        await client.showProject('my-project');

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project.json', {
          params: {},
        });
      });
    });

    describe('searchProjects() scoping', () => {
      it('should return project when scoped and query matches name', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.searchProjects('My Project');

        expect(result.projects).toHaveLength(1);
        expect(result.total_count).toBe(1);
      });

      it('should return project when scoped and query partially matches name', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.searchProjects('my');

        expect(result.projects).toHaveLength(1);
      });

      it('should return project when scoped and query matches identifier', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.searchProjects('my-project');

        expect(result.projects).toHaveLength(1);
      });

      it('should return project when scoped and query matches description', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            project: { ...scopedProject, description: 'A sample project for testing' },
          },
        });

        const result = await scopedClient.searchProjects('sample');

        expect(result.projects).toHaveLength(1);
      });

      it('should return empty when scoped and query does not match', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { project: scopedProject },
        });

        const result = await scopedClient.searchProjects('nonexistent');

        expect(result.projects).toHaveLength(0);
        expect(result.total_count).toBe(0);
      });

      it('should handle undefined description without TypeError when scoped', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            project: { ...scopedProject, description: undefined },
          },
        });

        const result = await scopedClient.searchProjects('nonexistent');

        expect(result.projects).toHaveLength(0);
      });

      it('should search all projects when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            projects: [
              { id: 1, identifier: 'alpha', name: 'Alpha', description: '' },
              { id: 2, identifier: 'beta', name: 'Beta', description: '' },
            ],
            total_count: 2,
          },
        });

        const result = await client.searchProjects('alpha');

        expect(result.projects).toHaveLength(1);
        expect(result.projects[0].identifier).toBe('alpha');
      });

      it('should clamp an oversized limit down to 100 results', async () => {
        const manyProjects = Array.from({ length: 150 }, (_, i) => ({
          id: i,
          identifier: `proj-${i}`,
          name: `Proj match ${i}`,
          description: '',
        }));
        mockAxiosInstance.get.mockResolvedValue({
          data: { projects: manyProjects, total_count: manyProjects.length },
        });

        const result = await client.searchProjects('match', { limit: 999999 });

        expect(result.projects).toHaveLength(100);
        expect(result.total_count).toBe(150);
      });

      it('should default the limit to 25 results when 0', async () => {
        const manyProjects = Array.from({ length: 50 }, (_, i) => ({
          id: i,
          identifier: `proj-${i}`,
          name: `Proj match ${i}`,
          description: '',
        }));
        mockAxiosInstance.get.mockResolvedValue({
          data: { projects: manyProjects, total_count: manyProjects.length },
        });

        const result = await client.searchProjects('match', { limit: 0 });

        expect(result.projects).toHaveLength(25);
      });
    });

    describe('listIssues() / searchIssues() scoping', () => {
      it('should force scope in params when scoped and no project_id', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { issues: [], total_count: 0 },
        });

        await scopedClient.listIssues();

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
          params: expect.objectContaining({ project_id: 'my-project' }),
        });
      });

      it('should succeed when scoped and project_id matches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({ '/issues.json': { data: { issues: [], total_count: 0 } } });

        await scopedClient.listIssues({ project_id: 'my-project' });

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
          params: expect.objectContaining({ project_id: 'my-project' }),
        });
      });

      it('should throw when scoped and project_id differs', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.listIssues({ project_id: 'other-project' })).rejects.toThrow(
          ProjectScopeError
        );
      });

      it('should force scope in searchIssues when scoped', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { results: [], total_count: 0 },
        });

        await scopedClient.searchIssues('test query');

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/search.json', {
          params: expect.objectContaining({ scope: 'project:my-project' }),
        });
      });

      it('should throw in searchIssues when scoped and project_id differs', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(
          scopedClient.searchIssues('test', { project_id: 'other-project' })
        ).rejects.toThrow(ProjectScopeError);
      });
    });

    describe('showIssue() scoping', () => {
      it('should succeed when scoped and issue.project.id matches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        const result = await scopedClient.showIssue(1);

        expect(result.id).toBe(1);
      });

      it('should throw when scoped and issue.project.id differs', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.showIssue(2)).rejects.toThrow(ProjectScopeError);
      });

      it('should return any issue when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { issue: outOfScopeIssue },
        });

        const result = await client.showIssue(2);

        expect(result.id).toBe(2);
        expect(result.project.id).toBe(99);
      });
    });

    describe('updateIssue() scoping', () => {
      it('sends no request at all for an empty payload', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);

        await expect(scopedClient.updateIssue(1, {})).rejects.toThrow('Nothing to update');

        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
        expect(mockAxiosInstance.put).not.toHaveBeenCalled();
      });

      it('should validate issue scope before PUT when scoped', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();
        mockAxiosInstance.put.mockResolvedValue({ data: {} });

        await scopedClient.updateIssue(1, { subject: 'Updated' });

        expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/1.json', expect.anything());
      });

      it('should throw when scoped and issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.updateIssue(2, { subject: 'Updated' })).rejects.toThrow(
          ProjectScopeError
        );
      });

      it('should succeed when scoped and options.project_id matches scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();
        mockAxiosInstance.put.mockResolvedValue({ data: {} });

        await scopedClient.updateIssue(1, { project_id: 'my-project' });

        expect(mockAxiosInstance.put).toHaveBeenCalled();
      });

      it('should throw when scoped and options.project_id differs', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.updateIssue(1, { project_id: 'other-project' })).rejects.toThrow(
          ProjectScopeError
        );
      });

      it('should throw before any PUT when the new parent issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.updateIssue(1, { parent_issue_id: 2 })).rejects.toThrow(
          ProjectScopeError
        );
        expect(mockAxiosInstance.put).not.toHaveBeenCalled();
      });

      it('should re-parent under an in-scope issue', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();
        mockAxiosInstance.put.mockResolvedValue({ data: {} });

        await scopedClient.updateIssue(1, { parent_issue_id: 1 });

        expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/1.json', {
          issue: { parent_issue_id: 1 },
        });
      });
    });

    describe('listTimeEntries() scoping', () => {
      it('should force project_id when scoped and no issue_id or project_id', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: { time_entries: [], total_count: 0 },
        });

        await scopedClient.listTimeEntries();

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
          params: expect.objectContaining({ project_id: 'my-project' }),
        });
      });

      it('should validate issue and omit project_id when scoped with issue_id only', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/time_entries.json': { data: { time_entries: [], total_count: 0 } },
        });

        await scopedClient.listTimeEntries({ issue_id: 1 });

        const getCall = mockAxiosInstance.get.mock.calls.find(
          (c: any[]) => c[0] === '/time_entries.json'
        );
        expect(getCall).toBeDefined();
        expect(getCall![1].params).not.toHaveProperty('project_id');
        expect(getCall![1].params).toHaveProperty('issue_id', 1);
      });

      it('should throw when scoped and project_id mismatches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.listTimeEntries({ project_id: 'other-project' })).rejects.toThrow(
          ProjectScopeError
        );
      });
    });

    describe('createTimeEntry() scoping', () => {
      it('should validate issue and omit project_id when scoped with issue_id only', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();
        mockAxiosInstance.post.mockResolvedValue({
          data: {
            time_entry: {
              id: 10,
              hours: 2,
              project: { id: 42, name: 'My Project' },
              user: { id: 1, name: 'Test User' },
              activity: { id: 1, name: 'Development' },
              spent_on: '2024-01-01',
              created_on: '2024-01-01T00:00:00Z',
              updated_on: '2024-01-01T00:00:00Z',
            },
          },
        });

        await scopedClient.createTimeEntry({ issue_id: 1, hours: 2 });

        expect(mockAxiosInstance.post).toHaveBeenCalledWith(
          '/time_entries.json',
          expect.objectContaining({
            time_entry: expect.not.objectContaining({ project_id: expect.anything() }),
          })
        );
      });

      it('should inject scope when scoped and no issue_id or project_id', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.post.mockResolvedValue({
          data: {
            time_entry: {
              id: 10,
              hours: 2,
              project: { id: 42, name: 'My Project' },
              user: { id: 1, name: 'Test User' },
              activity: { id: 1, name: 'Development' },
              spent_on: '2024-01-01',
              created_on: '2024-01-01T00:00:00Z',
              updated_on: '2024-01-01T00:00:00Z',
            },
          },
        });

        await scopedClient.createTimeEntry({ hours: 2 });

        expect(mockAxiosInstance.post).toHaveBeenCalledWith(
          '/time_entries.json',
          expect.objectContaining({
            time_entry: expect.objectContaining({ project_id: 'my-project' }),
          })
        );
      });

      it('should validate issue and omit project_id when scoped with issue_id + matching project_id', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();
        mockAxiosInstance.post.mockResolvedValue({
          data: {
            time_entry: {
              id: 10,
              hours: 2,
              project: { id: 42, name: 'My Project' },
              user: { id: 1, name: 'Test User' },
              activity: { id: 1, name: 'Development' },
              spent_on: '2024-01-01',
              created_on: '2024-01-01T00:00:00Z',
              updated_on: '2024-01-01T00:00:00Z',
            },
          },
        });

        await scopedClient.createTimeEntry({
          issue_id: 1,
          project_id: 'my-project',
          hours: 2,
        });

        const postPayload = mockAxiosInstance.post.mock.calls[0][1].time_entry;
        expect(postPayload.issue_id).toBe(1);
        expect(postPayload).not.toHaveProperty('project_id');
      });
    });

    describe('updateTimeEntry() scoping', () => {
      it('should succeed when scoped and time entry belongs to scoped project', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/time_entries/10.json') {
            return Promise.resolve({
              data: {
                time_entry: { id: 10, project: { id: 42, name: 'My Project' }, hours: 2 },
              },
            });
          }
          if (url === '/projects/my-project.json') {
            return Promise.resolve({ data: { project: scopedProject } });
          }
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });
        mockAxiosInstance.put.mockResolvedValue({ data: {} });

        await scopedClient.updateTimeEntry(10, { hours: 3 });

        expect(mockAxiosInstance.put).toHaveBeenCalledWith(
          '/time_entries/10.json',
          expect.anything()
        );
      });

      it('should throw when scoped and time entry belongs to different project', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/time_entries/10.json') {
            return Promise.resolve({
              data: {
                time_entry: { id: 10, project: { id: 99, name: 'Other Project' }, hours: 2 },
              },
            });
          }
          if (url === '/projects/my-project.json') {
            return Promise.resolve({ data: { project: scopedProject } });
          }
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.updateTimeEntry(10, { hours: 3 })).rejects.toThrow(
          ProjectScopeError
        );
      });
    });

    describe('listUsers() scoping', () => {
      it('should use memberships endpoint with scope when scoped and no projectId', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockResolvedValue({
          data: {
            memberships: [{ user: { id: 1, login: 'user1', firstname: 'U', lastname: 'One' } }],
          },
        });

        const result = await scopedClient.listUsers();

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project/memberships.json');
        expect(result).toHaveLength(1);
      });

      it('should throw when scoped and projectId mismatches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.listUsers('other-project')).rejects.toThrow(ProjectScopeError);
      });

      it('should use /users.json when unscoped and no projectId', async () => {
        mockAxiosInstance.get.mockResolvedValue({
          data: { users: [] },
        });

        await client.listUsers();

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/users.json');
      });
    });

    describe('listVersions() scoping', () => {
      it('reads the configured project when called with it', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/my-project/versions.json': { data: { versions: [], total_count: 0 } },
        });

        await scopedClient.listVersions('my-project');

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project/versions.json');
      });

      it('rejects another project without reading its versions', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/other-project.json': { data: { project: { id: 99 } } },
        });

        await expect(scopedClient.listVersions('other-project')).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.get).not.toHaveBeenCalledWith(
          '/projects/other-project/versions.json'
        );
      });

      it.each([42, '42'])("accepts the configured project's numeric id %j", async (projectId) => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/42/versions.json': { data: { versions: [], total_count: 0 } },
        });

        await scopedClient.listVersions(projectId);

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/42/versions.json');
      });

      it('rejects a numeric id of another project', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.listVersions(43)).rejects.toThrow(ProjectScopeError);
      });

      it('accepts the identifier when the scope is configured as a numeric id', async () => {
        const scopedClient = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: '42',
        });
        setupScopedGetMock({
          '/projects/42.json': { data: { project: scopedProject } },
          '/projects/my-project/versions.json': { data: { versions: [], total_count: 0 } },
        });

        await scopedClient.listVersions('my-project');

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project/versions.json');
      });
    });

    describe('listCategories() and createCategory() scoping', () => {
      it('reads the categories of the configured project', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/my-project/issue_categories.json': { data: { issue_categories: [] } },
        });

        await scopedClient.listCategories('my-project');

        expect(mockAxiosInstance.get).toHaveBeenCalledWith(
          '/projects/my-project/issue_categories.json'
        );
      });

      it('rejects another project without reading its categories', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/other-project.json': { data: { project: { id: 99 } } },
        });

        await expect(scopedClient.listCategories('other-project')).rejects.toThrow(
          ProjectScopeError
        );
        expect(mockAxiosInstance.get).not.toHaveBeenCalledWith(
          '/projects/other-project/issue_categories.json'
        );
      });

      it("accepts the configured project's numeric id", async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/42/issue_categories.json': { data: { issue_categories: [] } },
        });

        await scopedClient.listCategories(42);

        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/42/issue_categories.json');
      });

      it('rejects another project without creating a category in it', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/other-project.json': { data: { project: { id: 99 } } },
        });

        await expect(scopedClient.createCategory('other-project', { name: 'x' })).rejects.toThrow(
          ProjectScopeError
        );
        expect(mockAxiosInstance.post).not.toHaveBeenCalled();
      });

      it('creates a category in the configured project', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();
        mockAxiosInstance.post.mockResolvedValue({ data: { issue_category: { id: 5 } } });

        await scopedClient.createCategory('my-project', { name: 'x' });

        expect(mockAxiosInstance.post).toHaveBeenCalledWith(
          '/projects/my-project/issue_categories.json',
          { issue_category: { name: 'x' } }
        );
      });
    });

    describe('createRelation() scoping', () => {
      it('should succeed when scoped and both issues are in scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        const inScopeIssue2 = { ...inScopeIssue, id: 3 };
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json') {
            return Promise.resolve({ data: { project: scopedProject } });
          }
          if (url === '/issues/1.json') {
            return Promise.resolve({ data: { issue: inScopeIssue } });
          }
          if (url === '/issues/3.json') {
            return Promise.resolve({ data: { issue: inScopeIssue2 } });
          }
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });
        mockAxiosInstance.post.mockResolvedValue({
          data: {
            relation: {
              id: 1,
              issue_id: 1,
              issue_to_id: 3,
              relation_type: 'relates',
            },
          },
        });

        const result = await scopedClient.createRelation({
          issue_id: 1,
          issue_to_id: 3,
        });

        expect(result.relation.issue_id).toBe(1);
        expect(result.relation.issue_to_id).toBe(3);
      });

      it('should throw when scoped and source issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.createRelation({ issue_id: 2, issue_to_id: 1 })).rejects.toThrow(
          ProjectScopeError
        );
      });

      it('should throw when scoped and target issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(scopedClient.createRelation({ issue_id: 1, issue_to_id: 2 })).rejects.toThrow(
          ProjectScopeError
        );
      });
    });

    describe('createIssue() scoping', () => {
      it('should succeed when scoped and project_id matches', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        const createdIssue = { ...inScopeIssue, id: 10, subject: 'New issue' };
        setupScopedGetMock({ '/issues/10.json': { data: { issue: createdIssue } } });
        mockAxiosInstance.post.mockResolvedValue({ data: { issue: createdIssue } });

        const result = await scopedClient.createIssue({
          project_id: 'my-project',
          subject: 'New issue',
        });
        expect(result.id).toBe(10);
      });

      it('should throw when scoped and project_id differs', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(
          scopedClient.createIssue({ project_id: 'other-project', subject: 'Test' })
        ).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.post).not.toHaveBeenCalled();
      });

      it('should throw before any POST when the parent issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(
          scopedClient.createIssue({ project_id: 'my-project', subject: 'Sub', parent_issue_id: 2 })
        ).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.post).not.toHaveBeenCalled();
      });

      it('should create a subtask of an in-scope parent', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/issues/11.json': { data: { issue: { ...inScopeIssue, id: 11 } } },
        });
        mockAxiosInstance.post.mockResolvedValue({ data: { issue: { id: 11 } } });

        await scopedClient.createIssue({
          project_id: 'my-project',
          subject: 'Sub',
          parent_issue_id: 1,
        });

        expect(mockAxiosInstance.post).toHaveBeenCalledWith('/issues.json', {
          issue: { project_id: 'my-project', subject: 'Sub', parent_issue_id: 1 },
        });
      });
    });

    describe('commentIssue() scoping', () => {
      it('should succeed when scoped and issue is in scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/1.json') return Promise.resolve({ data: { issue: inScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });
        mockAxiosInstance.put.mockResolvedValue({ data: {} });

        await scopedClient.commentIssue(1, 'A comment');
        expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/1.json', {
          issue: { notes: 'A comment' },
        });
      });

      it('should throw when scoped and issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/2.json')
            return Promise.resolve({ data: { issue: outOfScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.commentIssue(2, 'A comment')).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.put).not.toHaveBeenCalled();
      });
    });

    describe('listJournals() transitive scoping', () => {
      it('should throw when scoped and issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/2.json')
            return Promise.resolve({
              data: { issue: { ...outOfScopeIssue, journals: [] } },
            });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.listJournals(2)).rejects.toThrow(ProjectScopeError);
      });
    });

    describe('updateJournal()/deleteJournal() scoping', () => {
      it('should validate issue scope before updating journal', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/1.json') return Promise.resolve({ data: { issue: inScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });
        mockAxiosInstance.put.mockResolvedValue({ data: {} });

        await scopedClient.updateJournal(1, 5, 'Updated notes');
        expect(mockAxiosInstance.put).toHaveBeenCalledWith('/issues/1/journals/5.json', {
          journal: { notes: 'Updated notes' },
        });
      });

      it('should throw when issue is out of scope for updateJournal', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/2.json')
            return Promise.resolve({ data: { issue: outOfScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.updateJournal(2, 5, 'notes')).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.put).not.toHaveBeenCalled();
      });

      it('should validate issue scope before deleting journal', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/1.json') return Promise.resolve({ data: { issue: inScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });
        mockAxiosInstance.delete.mockResolvedValue({ data: {} });

        await scopedClient.deleteJournal(1, 5);
        expect(mockAxiosInstance.delete).toHaveBeenCalledWith('/issues/1/journals/5.json');
      });

      it('should throw when issue is out of scope for deleteJournal', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/2.json')
            return Promise.resolve({ data: { issue: outOfScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.deleteJournal(2, 5)).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.delete).not.toHaveBeenCalled();
      });

      it('should return 404 when journal belongs to different issue (Redmine server-side)', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/1.json') return Promise.resolve({ data: { issue: inScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });
        const notFoundError = Object.assign(new Error('Not Found'), {
          response: { status: 404 },
          isAxiosError: true,
        });
        mockAxiosInstance.put.mockRejectedValue(notFoundError);

        await expect(scopedClient.updateJournal(1, 999, 'notes')).rejects.toThrow();
      });
    });

    describe('listRelations() scoping', () => {
      it('should validate issue scope before listing relations', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/1.json') return Promise.resolve({ data: { issue: inScopeIssue } });
          if (url === '/issues/1/relations.json')
            return Promise.resolve({ data: { relations: [] } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        const result = await scopedClient.listRelations(1);
        expect(result.relations).toEqual([]);
      });

      it('should throw when issue is out of scope for listRelations', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/2.json')
            return Promise.resolve({ data: { issue: outOfScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.listRelations(2)).rejects.toThrow(ProjectScopeError);
      });
    });

    describe('listTimeEntries() additional scoping', () => {
      it('should succeed when scoped + matching project_id, no issue_id', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/time_entries.json': { data: { time_entries: [], total_count: 0 } },
        });

        await scopedClient.listTimeEntries({ project_id: 'my-project' });
        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
          params: { limit: 25, project_id: 'my-project' },
        });
      });

      it('should validate both issue and project when both present', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/1.json') return Promise.resolve({ data: { issue: inScopeIssue } });
          if (url === '/time_entries.json')
            return Promise.resolve({ data: { time_entries: [], total_count: 0 } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await scopedClient.listTimeEntries({
          issue_id: 1,
          project_id: 'my-project',
        });
        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/time_entries.json', {
          params: { limit: 25, issue_id: 1 },
        });
      });
    });

    describe('createTimeEntry() additional scoping', () => {
      it('should throw when scoped + mismatching project_id, no issue_id', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock();

        await expect(
          scopedClient.createTimeEntry({ project_id: 'other-project', hours: 2 })
        ).rejects.toThrow(ProjectScopeError);
        expect(mockAxiosInstance.post).not.toHaveBeenCalled();
      });

      it('should throw when scoped + issue_id from wrong project', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json')
            return Promise.resolve({ data: { project: scopedProject } });
          if (url === '/issues/2.json')
            return Promise.resolve({ data: { issue: outOfScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.createTimeEntry({ issue_id: 2, hours: 2 })).rejects.toThrow(
          ProjectScopeError
        );
        expect(mockAxiosInstance.post).not.toHaveBeenCalled();
      });

      it('should inject scope as project_id when scoped + matching project_id, no issue_id', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        const mockEntry = { id: 1, hours: 2, project: { id: 42, name: 'My Project' } };
        setupScopedGetMock();
        mockAxiosInstance.post.mockResolvedValue({ data: { time_entry: mockEntry } });

        await scopedClient.createTimeEntry({ project_id: 'my-project', hours: 2 });
        expect(mockAxiosInstance.post).toHaveBeenCalledWith('/time_entries.json', {
          time_entry: expect.objectContaining({ project_id: 'my-project', hours: 2 }),
        });
      });
    });

    describe('updateTimeEntry() unscoped', () => {
      it('should update without validation when unscoped', async () => {
        mockAxiosInstance.put.mockResolvedValue({ data: {} });

        await client.updateTimeEntry(1, { hours: 5 });
        expect(mockAxiosInstance.put).toHaveBeenCalledWith('/time_entries/1.json', {
          time_entry: { hours: 5 },
        });
        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
      });
    });

    describe('listUsers() additional scoping', () => {
      it('should succeed when scoped + explicit matching projectId', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        setupScopedGetMock({
          '/projects/my-project/memberships.json': {
            data: { memberships: [{ user: { id: 1, login: 'user1' } }] },
          },
        });

        await scopedClient.listUsers('my-project');
        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project/memberships.json');
      });
    });

    describe('deleteRelation() unscoped', () => {
      it('should delete without validation when unscoped', async () => {
        mockAxiosInstance.delete.mockResolvedValue({ data: {} });

        await client.deleteRelation(5);
        expect(mockAxiosInstance.delete).toHaveBeenCalledWith('/relations/5.json');
        expect(mockAxiosInstance.get).not.toHaveBeenCalled();
      });
    });

    describe('scope resolution concurrent deduplication', () => {
      it('should share the same promise for concurrent calls', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        let resolveProject: ((value: unknown) => void) | undefined;
        const projectPromise = new Promise((resolve) => {
          resolveProject = resolve;
        });

        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/projects/my-project.json') return projectPromise;
          if (url.startsWith('/issues/')) return Promise.resolve({ data: { issue: inScopeIssue } });
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        const p1 = scopedClient.showIssue(1);
        const p2 = scopedClient.showIssue(1);

        resolveProject!({ data: { project: scopedProject } });

        await Promise.all([p1, p2]);

        const projectCalls = mockAxiosInstance.get.mock.calls.filter(
          (call: string[]) => call[0] === '/projects/my-project.json'
        );
        expect(projectCalls).toHaveLength(1);
      });
    });

    describe('project reference against the configured project', () => {
      const speedwave = { id: 2057, identifier: 'speedwave', name: 'Speedwave' };
      const operations: Array<
        [string, (c: RedmineClient, ref: string | number) => Promise<unknown>]
      > = [
        ['listIssues', (c, ref) => c.listIssues({ project_id: ref as string })],
        ['searchIssues', (c, ref) => c.searchIssues('q', { project_id: ref as string })],
        ['createIssue', (c, ref) => c.createIssue({ project_id: ref as string, subject: 's' })],
        ['listTimeEntries', (c, ref) => c.listTimeEntries({ project_id: ref as string })],
        ['createTimeEntry', (c, ref) => c.createTimeEntry({ project_id: ref as string, hours: 1 })],
        ['listUsers', (c, ref) => c.listUsers(ref as string)],
        ['listVersions', (c, ref) => c.listVersions(ref)],
        ['listCategories', (c, ref) => c.listCategories(ref)],
        ['createCategory', (c, ref) => c.createCategory(ref, { name: 'x' })],
        ['showProject', (c, ref) => c.showProject(ref)],
      ];

      function scopedTo(configured: string): RedmineClient {
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === `/projects/${configured}.json`) {
            return Promise.resolve({ data: { project: speedwave } });
          }
          return Promise.resolve({
            data: {
              project: speedwave,
              issue: { ...inScopeIssue, id: 1, project: { id: 2057, name: 'Speedwave' } },
              issues: [],
              results: [],
              time_entries: [],
              memberships: [],
              versions: [],
              issue_categories: [],
              total_count: 0,
            },
          });
        });
        mockAxiosInstance.post.mockResolvedValue({
          data: { issue: { id: 1 }, time_entry: { id: 1 }, issue_category: { id: 1 } },
        });
        return new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: configured,
        });
      }

      describe.each(['2057', 'speedwave'])('scope configured as %s', (configured) => {
        describe.each<[string | number, string]>([
          ['speedwave', 'identifier'],
          ['2057', 'id as string'],
          [2057, 'id as number'],
          [' speedwave ', 'identifier with spaces'],
        ])('reference %j (%s)', (reference) => {
          it.each(operations)('%s accepts it', async (_name, run) => {
            const scopedClient = scopedTo(configured);

            await expect(run(scopedClient, reference)).resolves.not.toThrow();
          });
        });

        describe.each<[string | number, string]>([
          ['tylia-ai-tool-for-vets', 'identifier'],
          ['2054', 'id as string'],
          [2054, 'id as number'],
          ['Speedwave', 'display name'],
        ])('reference %j of another project (%s)', (reference) => {
          it.each(operations)('%s rejects it without reading that project', async (_name, run) => {
            const scopedClient = scopedTo(configured);

            await expect(run(scopedClient, reference)).rejects.toThrow(ProjectScopeError);

            const urls = mockAxiosInstance.get.mock.calls.map((c: any[]) => c[0]);
            expect(urls).toEqual([`/projects/${configured}.json`]);
            expect(mockAxiosInstance.post).not.toHaveBeenCalled();
          });
        });

        it('names both forms, the display name and the request in the error', async () => {
          const scopedClient = scopedTo(configured);

          await expect(
            scopedClient.listIssues({ project_id: 'tylia-ai-tool-for-vets' })
          ).rejects.toThrow(
            "Project scope violation: this Redmine integration is limited to project 'Speedwave' (id 2057, identifier 'speedwave'); the request names 'tylia-ai-tool-for-vets'. Either form of the configured project works as project_id."
          );
        });

        it('says the issue belongs to another project without the project_id hint', async () => {
          const scopedClient = scopedTo(configured);
          mockAxiosInstance.get.mockImplementation((url: string) =>
            Promise.resolve(
              url === `/projects/${configured}.json`
                ? { data: { project: speedwave } }
                : { data: { issue: { ...outOfScopeIssue, project: { id: 2054, name: 'T' } } } }
            )
          );

          await expect(scopedClient.showIssue(2)).rejects.toThrow(
            "Project scope violation: this Redmine integration is limited to project 'Speedwave' (id 2057, identifier 'speedwave'); the requested resource belongs to project '2054'."
          );
        });

        it('does not print undefined when the issue has no project', async () => {
          const scopedClient = scopedTo(configured);
          mockAxiosInstance.get.mockImplementation((url: string) =>
            Promise.resolve(
              url === `/projects/${configured}.json`
                ? { data: { project: speedwave } }
                : { data: { issue: { id: 2 } } }
            )
          );

          const error = await scopedClient.showIssue(2).catch((e: Error) => e);

          expect(error).toBeInstanceOf(ProjectScopeError);
          expect((error as Error).message).toBe(
            "Project scope violation: this Redmine integration is limited to project 'Speedwave' (id 2057, identifier 'speedwave'); the requested resource has no project in the Redmine response."
          );
        });

        it('rejects a time entry of another project and one without a project', async () => {
          const scopedClient = scopedTo(configured);
          mockAxiosInstance.get.mockImplementation((url: string) =>
            Promise.resolve(
              url === `/projects/${configured}.json`
                ? { data: { project: speedwave } }
                : { data: { time_entry: { id: 7, project: { id: 2054 } } } }
            )
          );
          await expect(scopedClient.updateTimeEntry(7, { hours: 1 })).rejects.toThrow(
            "the requested resource belongs to project '2054'."
          );

          mockAxiosInstance.get.mockImplementation((url: string) =>
            Promise.resolve(
              url === `/projects/${configured}.json`
                ? { data: { project: speedwave } }
                : { data: { time_entry: { id: 7 } } }
            )
          );
          await expect(scopedClient.updateTimeEntry(7, { hours: 1 })).rejects.toThrow(
            'the requested resource has no project in the Redmine response.'
          );
          expect(mockAxiosInstance.put).not.toHaveBeenCalled();
        });

        it('queries Redmine with the configured reference', async () => {
          const scopedClient = scopedTo(configured);

          await scopedClient.listIssues({ project_id: 'speedwave' });

          expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
            params: expect.objectContaining({ project_id: configured }),
          });
        });

        it('resolves the scope with one request for all checks', async () => {
          const scopedClient = scopedTo(configured);

          await scopedClient.listIssues({ project_id: 'speedwave' });
          await scopedClient.listUsers('2057');
          await scopedClient.showIssue(1);

          const scopeCalls = mockAxiosInstance.get.mock.calls.filter(
            (c: any[]) => c[0] === `/projects/${configured}.json`
          );
          expect(scopeCalls).toHaveLength(1);
        });

        it('denies an issue of another project by its project id', async () => {
          const scopedClient = scopedTo(configured);
          mockAxiosInstance.get.mockImplementation((url: string) =>
            Promise.resolve(
              url === `/projects/${configured}.json`
                ? { data: { project: speedwave } }
                : { data: { issue: { ...outOfScopeIssue, project: { id: 2054, name: 'T' } } } }
            )
          );

          await expect(scopedClient.showIssue(2)).rejects.toThrow(
            "the requested resource belongs to project '2054'"
          );
        });
      });

      it('denies when the scope cannot be resolved and allows again after it can', async () => {
        const scopedClient = scopedTo('speedwave');
        mockAxiosInstance.get.mockRejectedValueOnce(new Error('Network error'));

        await expect(scopedClient.listIssues({ project_id: 'speedwave' })).rejects.toThrow(
          'Network error'
        );
        expect(mockAxiosInstance.get).toHaveBeenCalledTimes(1);

        await expect(scopedClient.listIssues({ project_id: 'speedwave' })).resolves.not.toThrow();
      });

      describe('scope configured with a value Redmine resolves but is not canonical', () => {
        it('lists and searches the configured project without rejecting its own value', async () => {
          const scopedClient = scopedTo('02057');

          const listed = await scopedClient.listProjects();
          const found = await scopedClient.searchProjects('speed');

          expect(listed.projects).toEqual([speedwave]);
          expect(found.projects).toEqual([speedwave]);
        });

        it('lists versions and categories of the resolved default project', async () => {
          const scopedClient = scopedTo('02057');

          const defaultProject = await scopedClient.getProjectScopeId();
          await scopedClient.listVersions(defaultProject as number);
          await scopedClient.listCategories(defaultProject as number);

          expect(defaultProject).toBe(2057);
          const urls = mockAxiosInstance.get.mock.calls.map((c: any[]) => c[0]);
          expect(urls).toContain('/projects/2057/versions.json');
          expect(urls).toContain('/projects/2057/issue_categories.json');
        });

        it('reports no default project when unscoped', async () => {
          await expect(client.getProjectScopeId()).resolves.toBeNull();
        });
      });

      it.each([
        [
          'listVersions',
          (c: RedmineClient) => c.listVersions(' speedwave '),
          'get',
          ['/projects/speedwave.json', '/projects/speedwave/versions.json'],
        ],
        [
          'listCategories',
          (c: RedmineClient) => c.listCategories(' speedwave '),
          'get',
          ['/projects/speedwave.json', '/projects/speedwave/issue_categories.json'],
        ],
        [
          'showProject',
          (c: RedmineClient) => c.showProject(' speedwave '),
          'get',
          ['/projects/speedwave.json', '/projects/speedwave.json'],
        ],
        [
          'createCategory',
          (c: RedmineClient) => c.createCategory(' speedwave ', { name: 'x' }),
          'post',
          ['/projects/speedwave/issue_categories.json'],
        ],
      ])('%s asks Redmine for the trimmed reference', async (_name, run, method, expected) => {
        const scopedClient = scopedTo('speedwave');

        await run(scopedClient);

        const urls = (mockAxiosInstance[method as 'get' | 'post'].mock.calls as any[][]).map(
          (c) => c[0] as string
        );
        expect(urls).toEqual(expected);
      });

      it('denies a numeric project_id of another project on updateIssue', async () => {
        const scopedClient = scopedTo('speedwave');

        await expect(scopedClient.updateIssue(1, { project_id: 2054 })).rejects.toThrow(
          ProjectScopeError
        );

        expect(mockAxiosInstance.put).not.toHaveBeenCalled();
      });

      it('denies when Redmine answers the scope request without a project id', async () => {
        const scopedClient = scopedTo('speedwave');
        mockAxiosInstance.get.mockResolvedValueOnce({
          data: { project: { identifier: 'speedwave', name: 'Speedwave' } },
        });

        await expect(scopedClient.listIssues({ project_id: 'speedwave' })).rejects.toThrow(
          ProjectScopeError
        );

        await expect(scopedClient.listIssues({ project_id: 'speedwave' })).resolves.not.toThrow();
        expect(mockAxiosInstance.get).toHaveBeenCalledTimes(3);
      });

      it('states the configured value when the scope project does not exist', async () => {
        const scopedClient = new RedmineClient(config, {
          host_url: 'https://redmine.example.com',
          project_id: 'gone',
        });
        vi.spyOn(axios, 'isAxiosError').mockReturnValue(true);
        mockAxiosInstance.get.mockRejectedValue(
          Object.assign(new Error('Not Found'), { response: { status: 404 } })
        );

        await expect(scopedClient.listIssues({ project_id: 'gone' })).rejects.toThrow(
          "Project scope violation: configured project is 'gone', but requested resource belongs to 'project not found"
        );
      });

      it('passes any reference through without a scope request when unscoped', async () => {
        mockAxiosInstance.get.mockResolvedValue({ data: { issues: [], total_count: 0 } });

        await client.listIssues({ project_id: 'tylia-ai-tool-for-vets' });

        expect(mockAxiosInstance.get).toHaveBeenCalledTimes(1);
        expect(mockAxiosInstance.get).toHaveBeenCalledWith('/issues.json', {
          params: expect.objectContaining({ project_id: 'tylia-ai-tool-for-vets' }),
        });
      });
    });

    describe('deleteRelation() scoping', () => {
      it('should succeed when scoped and relation source issue is in scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/relations/5.json') {
            return Promise.resolve({
              data: {
                relation: {
                  id: 5,
                  issue_id: 1,
                  issue_to_id: 3,
                  relation_type: 'relates',
                },
              },
            });
          }
          if (url === '/projects/my-project.json') {
            return Promise.resolve({ data: { project: scopedProject } });
          }
          if (url === '/issues/1.json') {
            return Promise.resolve({ data: { issue: inScopeIssue } });
          }
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });
        mockAxiosInstance.delete.mockResolvedValue({ data: {} });

        await scopedClient.deleteRelation(5);

        expect(mockAxiosInstance.delete).toHaveBeenCalledWith('/relations/5.json');
      });

      it('should throw when scoped and relation source issue is out of scope', async () => {
        const scopedClient = new RedmineClient(config, scopedProjectConfig);
        mockAxiosInstance.get.mockImplementation((url: string) => {
          if (url === '/relations/5.json') {
            return Promise.resolve({
              data: {
                relation: {
                  id: 5,
                  issue_id: 2,
                  issue_to_id: 3,
                  relation_type: 'relates',
                },
              },
            });
          }
          if (url === '/projects/my-project.json') {
            return Promise.resolve({ data: { project: scopedProject } });
          }
          if (url === '/issues/2.json') {
            return Promise.resolve({ data: { issue: outOfScopeIssue } });
          }
          return Promise.reject(new Error(`Unexpected GET ${url}`));
        });

        await expect(scopedClient.deleteRelation(5)).rejects.toThrow(ProjectScopeError);
      });
    });
  });
});

describe('initializeRedmineClient', () => {
  let mockAxiosInstance: any;

  beforeEach(() => {
    mockAxiosInstance = {
      get: vi.fn(),
      post: vi.fn(),
      put: vi.fn(),
      delete: vi.fn(),
      interceptors: {
        response: {
          use: vi.fn(),
        },
      },
    };

    mockedAxios.create = vi.fn().mockReturnValue(mockAxiosInstance);
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.spyOn(console, 'warn').mockImplementation(() => {});
  });

  afterEach(() => {
    vi.clearAllMocks();
    vi.restoreAllMocks();
  });

  it('should initialize client with config.json from /tokens/', async () => {
    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'valid-api-key-123';
      }
      if (path.includes('config.json')) {
        return JSON.stringify({
          host_url: 'https://redmine.example.com',
          project_id: 'test-project',
          project_name: 'Test Project',
          mappings: {
            status_new: 1,
          },
        });
      }
      throw new Error('File not found');
    });

    const client = await initializeRedmineClient();

    expect(client).not.toBeNull();
    expect(mockedFs.readFile).toHaveBeenCalledWith(expect.stringContaining('api_key'), 'utf-8');
    expect(mockedFs.readFile).toHaveBeenCalledWith(expect.stringContaining('config.json'), 'utf-8');
    expect(console.log).toHaveBeenCalledWith(expect.stringContaining('✅ Redmine: API key loaded'));
    expect(console.log).toHaveBeenCalledWith(expect.stringContaining('URL configured'));
  });

  it('should load mappings from config.json', async () => {
    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'valid-api-key-123';
      }
      if (path.includes('config.json')) {
        return JSON.stringify({
          host_url: 'https://redmine.example.com',
          mappings: {
            priority_high: 3,
          },
        });
      }
      throw new Error('File not found');
    });

    const client = await initializeRedmineClient();

    expect(client).not.toBeNull();
    expect(client?.getMappings()).toEqual({ priority_high: 3 });
  });

  it('should fall back to REDMINE_URL env var when config.json missing', async () => {
    process.env.REDMINE_URL = 'https://redmine-env.example.com';

    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'valid-api-key-123';
      }
      throw new Error('ENOENT');
    });

    const client = await initializeRedmineClient();

    expect(client).not.toBeNull();
    expect(console.log).toHaveBeenCalledWith(expect.stringContaining('REDMINE_URL env'));

    delete process.env.REDMINE_URL;
  });

  it('should return null when API key is empty', async () => {
    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return '   \n  ';
      }
      throw new Error('Should not reach here');
    });

    const result = await initializeRedmineClient();
    expect(result).toBeNull();
    expect(console.warn).toHaveBeenCalled();
  });

  it('should return null when API key file is missing', async () => {
    mockedFs.readFile.mockRejectedValue(new Error('ENOENT: file not found'));

    const result = await initializeRedmineClient();
    expect(result).toBeNull();
    expect(console.warn).toHaveBeenCalled();
  });

  it('should return null when no Redmine URL available', async () => {
    delete process.env.REDMINE_URL;

    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'valid-api-key-123';
      }
      throw new Error('ENOENT');
    });

    const result = await initializeRedmineClient();
    expect(result).toBeNull();
    expect(console.warn).toHaveBeenCalledWith(expect.stringContaining('No Redmine URL found'));
  });

  it('should return null when config.json has no host_url and no env var', async () => {
    delete process.env.REDMINE_URL;

    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'valid-api-key-123';
      }
      if (path.includes('config.json')) {
        return JSON.stringify({
          project_id: 'test',
        });
      }
      throw new Error('File not found');
    });

    const result = await initializeRedmineClient();
    expect(result).toBeNull();
    expect(console.warn).toHaveBeenCalled();
  });

  it('should handle invalid JSON in config.json gracefully', async () => {
    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'valid-api-key-123';
      }
      if (path.includes('config.json')) {
        return 'invalid json {';
      }
      throw new Error('File not found');
    });

    const result = await initializeRedmineClient();
    expect(result).toBeNull();
    expect(console.warn).toHaveBeenCalled();
  });

  it('should read from tokens directory for api_key and config', async () => {
    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'test-api-key';
      }
      if (path.includes('config.json')) {
        return JSON.stringify({
          host_url: 'https://redmine.example.com',
        });
      }
      throw new Error('File not found');
    });

    const client = await initializeRedmineClient();

    expect(client).not.toBeNull();
    expect(mockedFs.readFile).toHaveBeenCalledWith(expect.stringContaining('api_key'), 'utf-8');
    expect(mockedFs.readFile).toHaveBeenCalledWith(expect.stringContaining('config.json'), 'utf-8');
  });

  it('should initialize with empty mappings when not provided in config', async () => {
    mockedFs.readFile.mockImplementation(async (path: any) => {
      if (path.includes('api_key')) {
        return 'valid-api-key-123';
      }
      if (path.includes('config.json')) {
        return JSON.stringify({
          host_url: 'https://redmine.example.com',
        });
      }
      throw new Error('File not found');
    });

    const client = await initializeRedmineClient();

    expect(client).not.toBeNull();
    expect(client?.getMappings()).toEqual({});
  });

  describe('lazy project_name fetch', () => {
    it('should fetch project_name when project_id is set but project_name is absent', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'my-project',
          });
        }
        throw new Error('File not found');
      });

      mockAxiosInstance.get.mockResolvedValue({
        data: { project: { id: 42, name: 'My Project', identifier: 'my-project' } },
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBe('My Project');
      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/my-project.json');
    });

    it('should use existing project_name when both project_id and project_name are present', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'my-project',
            project_name: 'Existing Name',
          });
        }
        throw new Error('File not found');
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBe('Existing Name');
    });

    it('should handle network error from showProject gracefully', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'my-project',
          });
        }
        throw new Error('File not found');
      });

      mockAxiosInstance.get.mockRejectedValue(new Error('Network error'));

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBeUndefined();
      expect(console.warn).toHaveBeenCalledWith(
        expect.stringContaining('Could not fetch project name')
      );
    });

    it('keeps the error message of a failed project lookup out of the log', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'my-project',
          });
        }
        throw new Error('File not found');
      });
      mockAxiosInstance.get.mockRejectedValue(new Error('SENTINEL-997-redmine'));
      const logged = spyOnConsole();

      const client = await initializeRedmineClient();
      await client!.getConfig();

      expect(logged()).toContain('Could not fetch project name');
      expect(logged()).not.toContain('SENTINEL-997');
    });

    it('should handle 404 from showProject gracefully', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'nonexistent-project',
          });
        }
        throw new Error('File not found');
      });

      const axiosError = new AxiosError('Not Found', '404', undefined, undefined, {
        status: 404,
        statusText: 'Not Found',
        headers: {},
        config: {} as any,
        data: {},
      });
      mockAxiosInstance.get.mockRejectedValue(axiosError);

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBeUndefined();
      expect(console.warn).toHaveBeenCalledWith(
        expect.stringContaining('Could not fetch project name')
      );
    });

    it('should handle non-Error thrown by showProject gracefully, without logging it', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'my-project',
          });
        }
        throw new Error('File not found');
      });

      mockAxiosInstance.get.mockRejectedValue('string error');
      const logged = spyOnConsole();

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBeUndefined();
      expect(logged()).toContain('code=UNKNOWN');
      expect(logged()).not.toContain('string error');
    });

    it('should not fetch when project_id is absent and project_name is absent', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
          });
        }
        throw new Error('File not found');
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBeUndefined();
    });

    it('should not fetch when project_id is empty string', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: '',
          });
        }
        throw new Error('File not found');
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });

    it('should not fetch when project_id is null', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: null,
          });
        }
        throw new Error('File not found');
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });

    it('should fetch when project_id is "0" (valid slug, falsy in JS)', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: '0',
          });
        }
        throw new Error('File not found');
      });

      mockAxiosInstance.get.mockResolvedValue({
        data: { project: { id: 0, name: 'Zero Project', identifier: '0' } },
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBe('Zero Project');
      expect(mockAxiosInstance.get).toHaveBeenCalledWith('/projects/0.json');
    });

    it('should encode a project_id with special characters as one path segment', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'proj/with&special chars',
          });
        }
        throw new Error('File not found');
      });

      mockAxiosInstance.get.mockResolvedValue({
        data: {
          project: {
            id: 99,
            name: 'Special Project',
            identifier: 'proj/with&special chars',
          },
        },
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBe('Special Project');
      expect(mockAxiosInstance.get).toHaveBeenCalledWith(
        '/projects/proj%2Fwith%26special%20chars.json'
      );
    });

    it('should percent-encode a Unicode project_id', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'проект-юникод',
          });
        }
        throw new Error('File not found');
      });

      mockAxiosInstance.get.mockResolvedValue({
        data: {
          project: { id: 100, name: 'Unicode Project', identifier: 'проект-юникод' },
        },
      });

      const client = await initializeRedmineClient();

      expect(client).not.toBeNull();
      const cfg = await client!.getConfig();
      expect(cfg.project_name).toBe('Unicode Project');
      expect(mockAxiosInstance.get).toHaveBeenCalledWith(
        `/projects/${encodeURIComponent('проект-юникод')}.json`
      );
    });

    it('initializeRedmineClient resolves quickly when showProject hangs', async () => {
      mockedFs.readFile.mockImplementation(async (path: any) => {
        if (path.includes('api_key')) {
          return 'valid-api-key-123';
        }
        if (path.includes('config.json')) {
          return JSON.stringify({
            host_url: 'https://redmine.example.com',
            project_id: 'my-project',
          });
        }
        throw new Error('File not found');
      });

      mockAxiosInstance.get.mockImplementation(() => new Promise(() => {}));

      const t0 = Date.now();
      const client = await initializeRedmineClient();
      const elapsedMs = Date.now() - t0;

      expect(client).not.toBeNull();
      expect(elapsedMs).toBeLessThan(100);
    });
  });

  describe('getProjectName', () => {
    let projectClient: RedmineClient;
    const localConfig: RedmineConfig = {
      url: 'https://redmine.example.com',
      apiKey: 'test-api-key-123',
    };
    const projectConfig: RedmineProjectConfig = {
      host_url: 'https://redmine.example.com',
      project_id: 'my-project',
    };

    beforeEach(() => {
      mockAxiosInstance.get.mockReset();
      projectClient = new RedmineClient(localConfig, projectConfig);
    });

    it('memoizes successful fetch: 2 calls trigger 1 HTTP request', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: { project: { id: 42, name: 'My Project', identifier: 'my-project' } },
      });

      const a = await projectClient.getProjectName();
      const b = await projectClient.getProjectName();
      expect(a).toBe('My Project');
      expect(b).toBe('My Project');
      expect(mockAxiosInstance.get).toHaveBeenCalledTimes(1);
    });

    it('returns null and bounds wait when showProject hangs longer than timeout', async () => {
      vi.useFakeTimers();
      mockAxiosInstance.get.mockImplementation(() => new Promise(() => {}));

      const promise = projectClient.getProjectName();
      await vi.advanceTimersByTimeAsync(5_001);
      await expect(promise).resolves.toBeNull();

      vi.useRealTimers();
    });

    it('returns null when project_id is absent', async () => {
      const noScopeClient = new RedmineClient(localConfig, {
        host_url: 'https://redmine.example.com',
      });
      const name = await noScopeClient.getProjectName();
      expect(name).toBeNull();
      expect(mockAxiosInstance.get).not.toHaveBeenCalled();
    });

    it('caches successful result on subsequent calls (memo across N calls)', async () => {
      mockAxiosInstance.get.mockResolvedValue({
        data: { project: { id: 42, name: 'My Project', identifier: 'my-project' } },
      });

      for (let i = 0; i < 5; i++) {
        const name = await projectClient.getProjectName();
        expect(name).toBe('My Project');
      }
      expect(mockAxiosInstance.get).toHaveBeenCalledTimes(1);
    });

    it('getConfig returns within bound time when project_name fetch hangs', async () => {
      vi.useFakeTimers();
      mockAxiosInstance.get.mockImplementation(() => new Promise(() => {}));

      const promise = projectClient.getConfig();
      await vi.advanceTimersByTimeAsync(5_100);
      const cfg = await promise;
      expect(cfg.project_name).toBeUndefined();
      expect(cfg.project_id).toBe('my-project');
      expect(cfg.url).toBe('https://redmine.example.com');

      vi.useRealTimers();
    });
  });
});
