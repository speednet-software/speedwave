import { describe, it, expect } from 'vitest';
import {
  attentionCount,
  composeLogSources,
  elapsedSince,
  confirmationBody,
  healthSummary,
  projectRuns,
  needsAttention,
  otherLogProjects,
  piiNerDetail,
  sessionsPhrase,
} from './health-summary';
import { makeProject, makeService, makeSystemHealth } from '../testing/health-report';

describe('health-summary', () => {
  describe('needsAttention', () => {
    it('is true for an exited service and for one with restart_needed', () => {
      expect(needsAttention(makeService('a', { state: 'exited' }))).toBe(true);
      expect(needsAttention(makeService('a', { restart_needed: { reason: 'x' } }))).toBe(true);
    });

    it('is false for running, stopped and not created services', () => {
      expect(needsAttention(makeService('a'))).toBe(false);
      expect(needsAttention(makeService('a', { state: 'stopped' }))).toBe(false);
      expect(needsAttention(makeService('a', { state: 'not_created' }))).toBe(false);
    });
  });

  describe('attentionCount', () => {
    it('is zero before the first report', () => {
      expect(attentionCount(null)).toBe(0);
    });

    it('sums the services of every project', () => {
      const report = makeSystemHealth({
        projects: [
          makeProject('a', { services: [makeService('x', { state: 'exited' })] }),
          makeProject('b', {
            services: [makeService('y', { restart_needed: { reason: 'r' } }), makeService('z')],
          }),
        ],
      });

      expect(attentionCount(report)).toBe(2);
    });
  });

  describe('elapsedSince durations', () => {
    const NOW = Date.parse('2026-12-27T13:00:00Z');

    it.each([
      [0, 'under 1m'],
      [59_000, 'under 1m'],
      [52 * 60_000, '52m'],
      [(3 * 60 + 12) * 60_000, '3h 12m'],
      [(28 * 60 + 5) * 60_000, '1d 4h'],
      [-5_000, 'under 1m'],
    ])('%d ms ago is %s', (ms, expected) => {
      expect(elapsedSince(new Date(NOW - ms).toISOString(), NOW)).toBe(expected);
    });
  });

  describe('elapsedSince', () => {
    it('measures from the timestamp', () => {
      const now = Date.parse('2026-12-27T13:00:00Z');

      expect(elapsedSince('2026-12-27T12:00:00Z', now)).toBe('1h 0m');
    });

    it('is empty for a missing or unreadable timestamp', () => {
      expect(elapsedSince(null, 0)).toBe('');
      expect(elapsedSince('not a date', 0)).toBe('');
    });
  });

  describe('sessions phrases', () => {
    it('names chat tabs and CLI sessions with their plural', () => {
      expect(sessionsPhrase({ chat: 1, cli: 0 })).toBe('1 Desktop chat tab');
      expect(sessionsPhrase({ chat: 2, cli: 3 })).toBe('2 Desktop chat tabs, 3 CLI sessions');
    });

    it('says no sessions for zero and nothing for an unknown count', () => {
      expect(sessionsPhrase({ chat: 0, cli: 0 })).toBe('no sessions');
      expect(sessionsPhrase(null)).toBe('');
    });
  });

  describe('confirmationBody', () => {
    const project = (overrides: Parameters<typeof makeProject>[1]) => makeProject('a', overrides);

    it('lists the chat tabs and CLI sessions that would end', () => {
      expect(confirmationBody(project({ sessions: { chat: 2, cli: 1 } }))).toBe(
        'This ends 2 chat tabs in Desktop and 1 CLI session. The conversations stay in history.'
      );
      expect(confirmationBody(project({ sessions: { chat: 0, cli: 2 } }))).toContain(
        'This ends 2 CLI sessions.'
      );
    });

    it('is empty when no session runs', () => {
      expect(confirmationBody(project({ sessions: { chat: 0, cli: 0 } }))).toBe('');
    });

    it('says the count is unknown when claude runs and the count is missing', () => {
      expect(confirmationBody(project({ sessions: null }))).toContain('unknown');
    });

    it('is empty when the count is missing because claude does not run', () => {
      const stopped = project({
        sessions: null,
        services: [makeService('claude', { state: 'stopped' })],
      });

      expect(confirmationBody(stopped)).toBe('');
    });
  });

  describe('projectRuns', () => {
    it('follows the claude service, not the other services', () => {
      const claudeDown = makeProject('a', {
        services: [makeService('claude', { state: 'exited' }), makeService('proxy')],
      });

      expect(projectRuns(claudeDown)).toBe(false);
      expect(projectRuns(makeProject('a'))).toBe(true);
    });
  });

  describe('healthSummary', () => {
    const summary = (overrides: Parameters<typeof makeSystemHealth>[0]) =>
      healthSummary(makeSystemHealth(overrides));

    it('is green when every project runs', () => {
      expect(summary({})).toEqual({ text: 'All services running', tone: 'ok' });
    });

    it('is red when a service ended and amber when one waits for a restart', () => {
      const exited = makeProject('a', { services: [makeService('claude', { state: 'exited' })] });
      const waiting = makeProject('a', {
        services: [makeService('claude', { restart_needed: { reason: 'r' } })],
      });

      expect(summary({ projects: [exited] })).toEqual({
        text: '1 service ended unexpectedly',
        tone: 'failed',
      });
      expect(summary({ projects: [waiting] })).toEqual({
        text: '1 waiting for restart',
        tone: 'attention',
      });
    });

    it('is neutral while the VM runs without containers', () => {
      expect(summary({ projects: [] }).tone).toBe('neutral');
    });

    it('is neutral when every project is stopped or not created', () => {
      const stopped = makeProject('a', { services: [makeService('claude', { state: 'stopped' })] });
      const absent = makeProject('b', {
        services: [makeService('claude', { state: 'not_created' })],
      });

      expect(summary({ projects: [stopped, absent] })).toEqual({
        text: 'No service is running',
        tone: 'neutral',
      });
    });

    it('is not green when the read failed, even with an empty last read', () => {
      expect(summary({ read_error: 'timed out', projects: [] })).toEqual({
        text: 'The containers could not be read',
        tone: 'attention',
      });
      expect(summary({ read_error: 'timed out' }).tone).toBe('attention');
    });

    it('says the VM is stopped', () => {
      expect(summary({ vm: { running: false, vm_type: 'Lima' }, projects: [] }).text).toBe(
        'The VM is stopped'
      );
    });
  });

  describe('piiNerDetail', () => {
    it('joins the port and the holder', () => {
      expect(piiNerDetail({ state: 'ready', port: 5, holder: { kind: 'desktop' } })).toBe(
        'port 5 · held by Desktop'
      );
      expect(piiNerDetail({ state: 'running', port: 5, holder: { kind: 'cli', pid: 7 } })).toBe(
        'port 5 · held by CLI session (PID 7)'
      );
    });

    it('is empty for a detector without lock', () => {
      expect(piiNerDetail({ state: 'stopped', port: null, holder: null })).toBe('');
    });
  });

  describe('log sources', () => {
    const report = makeSystemHealth({
      projects: [
        makeProject('a', { services: [makeService('claude')] }),
        makeProject('b', {
          services: [makeService('claude'), makeService('mcp-x', { state: 'not_created' })],
        }),
      ],
    });

    it('keeps the active project unqualified, qualifies the others and skips services without a container', () => {
      expect(composeLogSources(report, 'a')).toEqual(['claude', 'b.claude']);
    });

    it('lists the projects other than the active one that have containers', () => {
      const absent = makeProject('c', {
        services: [makeService('claude', { state: 'not_created' })],
      });
      const withAbsent = makeSystemHealth({ projects: [...report.projects, absent] });

      expect(otherLogProjects(withAbsent, 'a')).toEqual(['b']);
      expect(otherLogProjects(report, null)).toEqual(['a', 'b']);
    });

    it('is empty before the first report', () => {
      expect(composeLogSources(null, 'a')).toEqual([]);
      expect(otherLogProjects(null, 'a')).toEqual([]);
    });
  });
});
