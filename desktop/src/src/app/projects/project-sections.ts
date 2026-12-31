interface ProjectSectionEntry {
  readonly id: 'general' | 'llm' | 'security' | 'integrations' | 'plugins' | 'ide';
  readonly label: string;
}

export const PROJECT_SECTIONS: readonly ProjectSectionEntry[] = [
  { id: 'general', label: 'General' },
  { id: 'llm', label: 'LLM configurations' },
  { id: 'security', label: 'Security and PII' },
  { id: 'integrations', label: 'Integrations' },
  { id: 'plugins', label: 'Plugins' },
  { id: 'ide', label: 'IDE' },
];

export const SIGN_IN_PARAM = 'signIn';

/** Identifier of a project subsection, as it appears in the route. */
export type ProjectSection = ProjectSectionEntry['id'];

/**
 * Whether a route segment names a project subsection.
 * @param value - The route segment.
 */
export function isProjectSection(value: string): value is ProjectSection {
  return PROJECT_SECTIONS.some((section) => section.id === value);
}

/**
 * Path of a project subsection, or of the Projects view when no project is given.
 * @param project - The project name, or null.
 * @param section - The subsection.
 */
export function projectSectionPath(project: string | null, section: ProjectSection): string {
  return project === null ? '/projects' : `/projects/${encodeURIComponent(project)}/${section}`;
}
