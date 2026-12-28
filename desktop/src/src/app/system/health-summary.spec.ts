import { describe, it, expect } from 'vitest';
import {
  composeLogSources,
  elapsedSince,
  otherLogProjects,
  piiNerDetail,
  sessionsPhrase,
} from './health-summary';

describe('health-summary', () => {
  describe('elapsedSince', () => {
    const NOW = Date.parse('2026-12-27T13:00:00Z');

    it.each([
      [0, 'under 1m'],
      [59_000, 'under 1m'],
      [(28 * 60 + 5) * 60_000, '1d 4h'],
      [-5_000, 'under 1m'],
    ])('%d ms ago is %s', (ms, expected) => {
      expect(elapsedSince(new Date(NOW - ms).toISOString(), NOW)).toBe(expected);
    });

    it('is empty for a missing or unreadable timestamp', () => {
      expect(elapsedSince(null, 0)).toBe('');
      expect(elapsedSince('not a date', 0)).toBe('');
    });
  });

  describe('sessionsPhrase', () => {
    it('uses the singular for one chat tab and says nothing for an unknown count', () => {
      expect(sessionsPhrase({ chat: 1, cli: 0 })).toBe('1 Desktop chat tab');
      expect(sessionsPhrase(null)).toBe('');
    });
  });

  describe('piiNerDetail', () => {
    it('is empty for a detector without a lock', () => {
      expect(piiNerDetail({ state: 'stopped', port: null, holder: null })).toBe('');
    });
  });

  describe('log sources before the first report', () => {
    it('are empty', () => {
      expect(composeLogSources(null, 'a')).toEqual([]);
      expect(otherLogProjects(null, 'a')).toEqual([]);
    });
  });
});
