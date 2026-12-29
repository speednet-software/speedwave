import { describe, it, expect } from 'vitest';
import { projectInitials, projectSwatch } from './project-identity';

describe('project identity', () => {
  it('takes the first letters of the first two parts of a multi-part name', () => {
    expect(projectInitials('acme-bank-core')).toBe('ab');
    expect(projectInitials('my_project.v2')).toBe('mp');
    expect(projectInitials('Acme Bank')).toBe('ab');
  });

  it('takes the first two letters of a one-part name', () => {
    expect(projectInitials('resql')).toBe('re');
    expect(projectInitials('x')).toBe('x');
  });

  it('gives the same name the same colour on every call', () => {
    expect(projectSwatch('acme-bank-core')).toBe(projectSwatch('acme-bank-core'));
  });

  it('picks one of the eight palette slots', () => {
    for (const name of ['a', 'resql', 'acme-bank-core', 'zeta', 'ünïcode']) {
      expect(projectSwatch(name)).toMatch(/^var\(--sw-[0-7]\)$/);
    }
  });

  it('does not depend on the other projects', () => {
    const alone = projectSwatch('resql');
    const among = ['one', 'two', 'resql'].map(projectSwatch)[2];
    expect(among).toBe(alone);
  });
});
