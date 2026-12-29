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

  it('gives fixed names fixed palette slots', () => {
    expect(projectSwatch('acme-bank-core')).toBe('var(--sw-5)');
    expect(projectSwatch('resql')).toBe('var(--sw-3)');
    expect(projectSwatch('alpha')).toBe('var(--sw-6)');
    expect(projectSwatch('beta')).toBe('var(--sw-0)');
    expect(projectSwatch('gamma')).toBe('var(--sw-7)');
  });

  it('keeps the colour of a name when the project list is reordered', () => {
    const names = ['alpha', 'beta', 'gamma', 'resql', 'acme-bank-core'];
    const swatchOf = (list: string[]) =>
      Object.fromEntries(list.map((name) => [name, projectSwatch(name)]));
    const before = swatchOf(names);
    expect(swatchOf([...names].reverse())).toEqual(before);
    expect(swatchOf([names[2], names[4], names[0], names[3], names[1]])).toEqual(before);
    expect(swatchOf(names.slice(3))).toEqual({
      resql: before['resql'],
      'acme-bank-core': before['acme-bank-core'],
    });
  });
});
