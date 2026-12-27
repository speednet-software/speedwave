import { describe, it, expect } from 'vitest';
import {
  attentionCount,
  composeLogSources,
  elapsedSince,
  endingSessionsPhrase,
  formatDuration,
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

  describe('formatDuration', () => {
    it.each([
      [0, 'under 1m'],
      [59_000, 'under 1m'],
      [52 * 60_000, '52m'],
      [(3 * 60 + 12) * 60_000, '3h 12m'],
      [(28 * 60 + 5) * 60_000, '1d 4h'],
      [-5_000, 'under 1m'],
    ])('%d ms is %s', (ms, expected) => {
      expect(formatDuration(ms)).toBe(expected);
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

    it('lists what an operation ends', () => {
      expect(endingSessionsPhrase({ chat: 2, cli: 1 })).toBe(
        '2 chat tabs in Desktop and 1 CLI session'
      );
      expect(endingSessionsPhrase({ chat: 0, cli: 2 })).toBe('2 CLI sessions');
      expect(endingSessionsPhrase(null)).toBe('');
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

    it('lists the projects other than the active one', () => {
      expect(otherLogProjects(report, 'a')).toEqual(['b']);
      expect(otherLogProjects(report, null)).toEqual(['a', 'b']);
    });

    it('is empty before the first report', () => {
      expect(composeLogSources(null, 'a')).toEqual([]);
      expect(otherLogProjects(null, 'a')).toEqual([]);
    });
  });
});
