const PALETTE_SIZE = 8;

/**
 * Two lowercase letters naming a project: the first letters of the first two parts of the name
 * (split on `-`, `_`, `.` and space), or the first two letters of a one-part name.
 * @param name - Project name.
 */
export function projectInitials(name: string): string {
  const parts = name.split(/[-_. ]+/).filter((part) => part !== '');
  const letters = parts.length > 1 ? parts[0][0] + parts[1][0] : name.slice(0, 2);
  return letters.toLowerCase();
}

/**
 * Colour token of a project: a hash of its name picks one of the eight palette slots, so the
 * colour does not depend on the order of the project list.
 * @param name - Project name.
 */
export function projectSwatch(name: string): string {
  let hash = 0;
  for (const char of name) {
    hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  }
  return `var(--sw-${hash % PALETTE_SIZE})`;
}
