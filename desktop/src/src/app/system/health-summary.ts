import type {
  PiiNerHealth,
  ProjectHealth,
  ServiceHealth,
  SessionCounts,
  SystemHealthReport,
} from '../models/health';
import { serviceMemoryHot, vmMemoryHot } from './memory-summary';

const CLAUDE_SERVICE = 'claude';

interface HealthTotals {
  exited: number;
  restartNeeded: number;
  runningProjects: number;
  runningContainers: number;
}

type SummaryTone = 'ok' | 'attention' | 'failed' | 'neutral';

interface HealthSummary {
  text: string;
  tone: SummaryTone;
}

/**
 * Number of services that need attention across all projects, plus one when the VM memory is nearly full.
 * @param report - Latest system health report, or null before the first fetch.
 */
export function attentionCount(report: SystemHealthReport | null): number {
  if (!report) return 0;
  const services = report.projects.reduce(
    (n, p) => n + p.services.filter(needsAttention).length,
    0
  );
  return services + (vmMemoryHot(report) ? 1 : 0);
}

/**
 * The sentence that heads the Health tab with the tone of its dot.
 * @param report - Latest system health report.
 */
export function healthSummary(report: SystemHealthReport): HealthSummary {
  const { exited, restartNeeded, runningContainers } = healthTotals(report.projects);
  const idle = report.projects
    .flatMap((p) => p.services)
    .filter((s) => s.state === 'stopped' || s.state === 'not_created').length;
  const waiting = [
    exited > 0 ? `${counted(exited, 'service', 'services')} ended unexpectedly` : '',
    restartNeeded > 0 ? `${restartNeeded} waiting for restart` : '',
  ].filter((part) => part !== '');
  const nearLimit = report.projects.flatMap((p) => p.services).filter(serviceMemoryHot).length;
  const memoryWarnings = [
    nearLimit > 0 ? `${counted(nearLimit, 'service', 'services')} near the memory limit` : '',
    vmMemoryHot(report) ? 'VM memory nearly full' : '',
  ].filter((part) => part !== '');
  const cases: [boolean, HealthSummary][] = [
    [waiting.length > 0, { text: waiting.join(', '), tone: exited > 0 ? 'failed' : 'attention' }],
    [memoryWarnings.length > 0, { text: memoryWarnings.join(', '), tone: 'attention' }],
    [report.read_error !== null, { text: 'The containers could not be read', tone: 'attention' }],
    [!report.vm.running, { text: 'The VM is stopped', tone: 'neutral' }],
    [
      report.projects.length === 0,
      { text: 'No project has containers in the VM', tone: 'neutral' },
    ],
    [runningContainers === 0, { text: 'No service is running', tone: 'neutral' }],
    [idle > 0, { text: `${counted(idle, 'service', 'services')} not running`, tone: 'neutral' }],
  ];
  return cases.find(([applies]) => applies)?.[1] ?? { text: 'All services running', tone: 'ok' };
}

/**
 * Counts that head the Health tab.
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
 * What stopping or restarting would end, for the confirmation dialog; empty when nothing would end.
 * @param project - Project stack whose `claude` container the operation touches.
 */
export function confirmationBody(project: ProjectHealth): string {
  const { sessions } = project;
  const ending = [
    sessions && sessions.chat > 0
      ? counted(sessions.chat, 'chat tab in Desktop', 'chat tabs in Desktop')
      : '',
    sessions && sessions.cli > 0 ? counted(sessions.cli, 'CLI session', 'CLI sessions') : '',
  ].filter((part) => part !== '');
  const unknown = sessions === null && projectRuns(project);
  const bodies: [boolean, string][] = [
    [ending.length > 0, `This ends ${ending.join(' and ')}. The conversations stay in history.`],
    [
      unknown,
      'The number of sessions in this project is unknown, so sessions may end. The conversations stay in history.',
    ],
  ];
  return bodies.find(([applies]) => applies)?.[1] ?? '';
}

/**
 * Who uses the project, for the project header; empty when the count is unknown.
 * @param sessions - Session counts of a project, or null when unknown.
 */
export function sessionsPhrase(sessions: SessionCounts | null): string {
  if (!sessions) return '';
  const parts = [
    sessions.chat > 0 ? counted(sessions.chat, 'Desktop chat tab', 'Desktop chat tabs') : '',
    sessions.cli > 0 ? counted(sessions.cli, 'CLI session', 'CLI sessions') : '',
  ].filter((part) => part !== '');
  return parts.length > 0 ? parts.join(', ') : 'no sessions';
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
 * Port and holder of the PII NER detector, e.g. `port 51734 · held by CLI session (PID 4812)`.
 * @param pii - Detector health from the host section.
 */
export function piiNerDetail(pii: PiiNerHealth): string {
  const parts = [
    pii.port !== null ? `port ${pii.port}` : '',
    pii.holder?.kind === 'desktop' ? 'held by Desktop' : '',
    pii.holder?.kind === 'cli' ? `held by CLI session (PID ${pii.holder.pid})` : '',
  ];
  return parts.filter((part) => part !== '').join(' · ');
}

/**
 * Compose log sources of every project; another project's are prefixed with `<project>.`.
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
 * Names of the projects with containers whose logs the log command reads besides the active one.
 * @param report - Latest system health report, or null.
 * @param activeProject - Name of the active project.
 */
export function otherLogProjects(
  report: SystemHealthReport | null,
  activeProject: string | null
): string[] {
  if (!report) return [];
  return report.projects
    .filter((p) => p.name !== activeProject && p.services.some((s) => s.state !== 'not_created'))
    .map((p) => p.name);
}

/**
 * Whether a service needs the person's attention: it ended on its own, waits for a restart or nears its memory limit.
 * @param service - Service of a project stack.
 */
export function needsAttention(service: ServiceHealth): boolean {
  return service.state === 'exited' || service.restart_needed !== null || serviceMemoryHot(service);
}

/**
 * Whether the project runs: its `claude` service is running.
 * @param project - Project stack.
 */
export function projectRuns(project: ProjectHealth): boolean {
  return project.services.some((s) => s.name === CLAUDE_SERVICE && s.state === 'running');
}

function counted(count: number, singular: string, plural: string): string {
  return `${count} ${count === 1 ? singular : plural}`;
}

function formatDuration(ms: number): string {
  const minutes = Math.floor(Math.max(ms, 0) / 60_000);
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor((minutes % 1440) / 60);
  const forms: [boolean, string][] = [
    [minutes < 1, 'under 1m'],
    [days > 0, `${days}d ${hours}h`],
    [hours > 0, `${hours}h ${minutes % 60}m`],
  ];
  return forms.find(([applies]) => applies)?.[1] ?? `${minutes}m`;
}
