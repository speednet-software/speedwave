const PALETTE_SIZE = 8;

/**
 * Two-letter initials of a project name.
 * @param name - The project name.
 */
export function projectInitials(name: string): string {
  const parts = name.split(/[-_. ]+/).filter((part) => part !== '');
  const letters = parts.length > 1 ? parts[0][0] + parts[1][0] : name.slice(0, 2);
  return letters.toLowerCase();
}

/**
 * Colour token of a project.
 * @param name - The project name.
 */
export function projectSwatch(name: string): string {
  let hash = 0;
  for (const char of name) {
    hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  }
  return `var(--sw-${hash % PALETTE_SIZE})`;
}
