import type {
  PiiNerHealth,
  ProjectHealth,
  ServiceHealth,
  SessionCounts,
  SystemHealthReport,
} from '../models/health';

/**
 * Whether a service needs the person's attention: it ended on its own or waits for a restart.
 * @param service - Service of a project stack.
 */
export function needsAttention(service: ServiceHealth): boolean {
  return service.state === 'exited' || service.restart_needed !== null;
}

/**
 * Number of services that ended unexpectedly or wait for a restart, across all projects.
 * @param report - Latest system health report, or null before the first fetch.
 */
export function attentionCount(report: SystemHealthReport | null): number {
  if (!report) return 0;
  return report.projects.reduce((n, p) => n + p.services.filter(needsAttention).length, 0);
}

/** Counts that head the Health tab. */
export interface HealthTotals {
  exited: number;
  restartNeeded: number;
  runningProjects: number;
  runningContainers: number;
}

/**
 * Totals over all project stacks.
 * @param projects - Project stacks of the report.
 */
export function healthTotals(projects: readonly ProjectHealth[]): HealthTotals {
  const services = projects.flatMap((p) => p.services);
  return {
    exited: services.filter((s) => s.state === 'exited').length,
    restartNeeded: services.filter((s) => s.restart_needed !== null).length,
    runningProjects: projects.filter(projectRuns).length,
    runningContainers: services.filter((s) => s.state === 'running').length,
  };
}

/**
 * Whether any service of the project runs.
 * @param project - Project stack.
 */
export function projectRuns(project: ProjectHealth): boolean {
  return project.services.some((s) => s.state === 'running');
}

/**
 * Number of sessions that run in the project's `claude` container.
 * @param sessions - Session counts of a project, or null when unknown.
 */
export function sessionTotal(sessions: SessionCounts | null): number {
  return sessions ? sessions.chat + sessions.cli : 0;
}

/**
 * Plural phrase, e.g. "2 chat tabs" or "1 CLI session".
 * @param count - How many.
 * @param singular - Noun for one.
 * @param plural - Noun for several.
 */
function counted(count: number, singular: string, plural: string): string {
  return `${count} ${count === 1 ? singular : plural}`;
}

/**
 * Who uses the project, for the project header; empty when the count is unknown.
 * @param sessions - Session counts of a project, or null when unknown.
 */
export function sessionsPhrase(sessions: SessionCounts | null): string {
  if (!sessions) return '';
  const parts: string[] = [];
  if (sessions.chat > 0)
    parts.push(counted(sessions.chat, 'Desktop chat tab', 'Desktop chat tabs'));
  if (sessions.cli > 0) parts.push(counted(sessions.cli, 'CLI session', 'CLI sessions'));
  return parts.length > 0 ? parts.join(', ') : 'no sessions';
}

/**
 * The sessions an operation would end, for the confirmation dialog.
 * @param sessions - Session counts of a project, or null when unknown.
 */
export function endingSessionsPhrase(sessions: SessionCounts | null): string {
  if (!sessions) return '';
  const parts: string[] = [];
  if (sessions.chat > 0)
    parts.push(counted(sessions.chat, 'chat tab in Desktop', 'chat tabs in Desktop'));
  if (sessions.cli > 0) parts.push(counted(sessions.cli, 'CLI session', 'CLI sessions'));
  return parts.join(' and ');
}

/**
 * Short duration such as `3h 12m`, `52m`, `1d 4h` or `under 1m`.
 * @param ms - Duration in milliseconds.
 */
export function formatDuration(ms: number): string {
  const minutes = Math.floor(Math.max(ms, 0) / 60_000);
  if (minutes < 1) return 'under 1m';
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor((minutes % 1440) / 60);
  if (days > 0) return `${days}d ${hours}h`;
  if (hours > 0) return `${hours}h ${minutes % 60}m`;
  return `${minutes}m`;
}

/**
 * Time since a timestamp, or an empty string when it is missing or unreadable.
 * @param iso - ISO timestamp from the report.
 * @param now - Current time in milliseconds.
 */
export function elapsedSince(iso: string | null, now: number): string {
  const at = iso ? Date.parse(iso) : NaN;
  return Number.isNaN(at) ? '' : formatDuration(now - at);
}

/**
 * Label of the PII NER detector's state with its holder, e.g. `ready · port 51734 · held by CLI session (PID 4812)`.
 * @param pii - Detector health from the host section.
 */
export function piiNerDetail(pii: PiiNerHealth): string {
  const parts: string[] = [];
  if (pii.port !== null) parts.push(`port ${pii.port}`);
  if (pii.holder?.kind === 'desktop') parts.push('held by Desktop');
  if (pii.holder?.kind === 'cli') parts.push(`held by CLI session (PID ${pii.holder.pid})`);
  return parts.join(' · ');
}

/**
 * Names of the compose log sources of every project in the report. The active project's services keep
 * their plain name; another project's are prefixed with `<project>.`, as the log command prefixes them.
 * @param report - Latest system health report, or null.
 * @param activeProject - Name of the active project.
 */
export function composeLogSources(
  report: SystemHealthReport | null,
  activeProject: string | null
): string[] {
  if (!report) return [];
  return report.projects.flatMap((p) =>
    p.services
      .filter((s) => s.state !== 'not_created')
      .map((s) => (p.name === activeProject ? s.name : `${p.name}.${s.name}`))
  );
}

/**
 * Names of the projects whose logs the log command reads besides the active one.
 * @param report - Latest system health report, or null.
 * @param activeProject - Name of the active project.
 */
export function otherLogProjects(
  report: SystemHealthReport | null,
  activeProject: string | null
): string[] {
  if (!report) return [];
  return report.projects.map((p) => p.name).filter((name) => name !== activeProject);
}
