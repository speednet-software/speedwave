import type {
  MemoryHealth,
  ProjectHealth,
  ServiceHealth,
  SystemHealthReport,
} from '../models/health';
import { formatBytes } from '../shared/format-bytes';

const SERVICE_WARNING_RATIO = 0.8;
const VM_WARNING_RATIO = 0.85;
const SYSTEM_COLOUR = 'var(--ink-mute)';
const FREE_COLOUR = 'var(--bg-3)';

type ServiceMemoryCell =
  | { kind: 'usage'; used: string; limit: string; percent: number; fill: number; hot: boolean }
  | { kind: 'note'; text: string };

interface MemorySegment {
  label: string;
  value: string;
  width: number;
  colour: string;
  free: boolean;
}

interface MemoryLine {
  label: string;
  value: string;
}

interface MemoryPanel {
  failure: string | null;
  title: string;
  percent: number | null;
  hot: boolean;
  segments: MemorySegment[];
  lines: MemoryLine[];
  vmProcess: string | null;
}

/**
 * Whether a running service uses 80% or more of its memory limit.
 * @param service - Service of a project stack.
 */
export function serviceMemoryHot(service: ServiceHealth): boolean {
  const memory = service.memory;
  return memory !== null && memory.limit > 0 && memory.used / memory.limit >= SERVICE_WARNING_RATIO;
}

/**
 * Whether the VM uses 85% or more of its memory allocation.
 * @param report - Latest system health report.
 */
export function vmMemoryHot(report: SystemHealthReport): boolean {
  const { vm_used: used, vm_allocated: allocated, read_error: failure } = report.memory;
  return (
    report.vm.running &&
    failure === null &&
    used !== null &&
    allocated !== null &&
    allocated > 0 &&
    used / allocated >= VM_WARNING_RATIO
  );
}

/**
 * What the memory column of a service row shows.
 * @param service - Service of a project stack.
 */
export function serviceMemoryCell(service: ServiceHealth): ServiceMemoryCell {
  const memory = service.memory;
  const idle = service.state === 'running' ? 'memory unknown' : 'not running';
  const percent = memory && memory.limit > 0 ? Math.round((100 * memory.used) / memory.limit) : 0;
  return memory
    ? {
        kind: 'usage',
        used: formatBytes(memory.used),
        limit: formatBytes(memory.limit),
        percent,
        fill: Math.min(percent, 100),
        hot: serviceMemoryHot(service),
      }
    : { kind: 'note', text: idle };
}

/**
 * Memory the services of a project use together, formatted; empty when no service reports memory.
 * @param project - Project stack.
 */
export function projectMemoryText(project: ProjectHealth): string {
  const total = projectMemoryBytes(project);
  return total === null ? '' : formatBytes(total);
}

/**
 * The Memory panel above the Host section.
 * @param report - Latest system health report.
 * @param colours - Panel colour of each project by name.
 */
export function memoryPanel(
  report: SystemHealthReport,
  colours: ReadonlyMap<string, string>
): MemoryPanel {
  const memory = report.memory;
  const failure = memory.read_error;
  const hot = vmMemoryHot(report);
  const { vm_used: used, vm_allocated: allocated } = memory;
  const percent = used !== null && allocated ? Math.round((100 * used) / allocated) : null;
  return {
    failure,
    title: panelTitle(memory),
    percent,
    hot,
    segments: failure === null ? memorySegments(report, colours) : [],
    lines: memoryLines(report, failure === null),
    vmProcess: failure === null ? vmProcessNote(memory.vm_host_resident) : null,
  };
}

/**
 * Type, allocation and use of the VM for its row in the Host section.
 * @param report - Latest system health report.
 */
export function vmDetail(report: SystemHealthReport): string {
  const { vm_allocated: allocated, vm_used: used, read_error: failure } = report.memory;
  const usage: [boolean, string][] = [
    [used !== null, `${formatBytes(used ?? 0)} used`],
    [report.vm.running && failure !== null, 'usage unknown'],
  ];
  const parts = [
    report.vm.vm_type,
    allocated !== null ? formatBytes(allocated) : '',
    usage.find(([applies]) => applies)?.[1] ?? '',
  ];
  return parts.filter((part) => part !== '').join(' · ');
}

/**
 * Memory of the `mcp-os` process for the Host section; empty when unknown.
 * @param report - Latest system health report.
 */
export function mcpOsMemoryText(report: SystemHealthReport): string {
  const resident = report.memory.mcp_os_resident;
  return resident === null ? '' : formatBytes(resident);
}

function projectMemoryBytes(project: ProjectHealth): number | null {
  const reported = project.services.flatMap((s) => (s.memory ? [s.memory.used] : []));
  return reported.length > 0 ? reported.reduce((sum, used) => sum + used, 0) : null;
}

function panelTitle(memory: MemoryHealth): string {
  const { vm_used: used, vm_allocated: allocated, read_error: failure } = memory;
  let title = 'The VM is not running';
  if (failure !== null) {
    title = 'Memory usage unavailable';
  } else if (used !== null && allocated !== null) {
    title = `${formatBytes(used)} of ${formatBytes(allocated)} used in the VM`;
  } else if (used !== null) {
    title = `${formatBytes(used)} used in the VM`;
  }
  return title;
}

function memorySegments(
  report: SystemHealthReport,
  colours: ReadonlyMap<string, string>
): MemorySegment[] {
  const { vm_used: used, vm_allocated: allocated } = report.memory;
  const projects = report.projects
    .map((p) => ({ label: p.name, bytes: projectMemoryBytes(p) ?? 0, colour: colours.get(p.name) }))
    .filter((p) => p.bytes > 0);
  const inContainers = projects.reduce((sum, p) => sum + p.bytes, 0);
  const parts = [
    ...projects.map((p) => ({ ...p, colour: p.colour ?? SYSTEM_COLOUR, free: false })),
    {
      label: 'VM system and cache',
      bytes: Math.max((used ?? 0) - inContainers, 0),
      colour: SYSTEM_COLOUR,
      free: false,
    },
    {
      label: 'free',
      bytes: Math.max((allocated ?? 0) - (used ?? 0), 0),
      colour: FREE_COLOUR,
      free: true,
    },
  ];
  const scale = Math.max(allocated ?? 0, used ?? 0);
  return used === null || scale === 0
    ? []
    : parts
        .filter((p) => p.bytes > 0)
        .map((p) => ({
          label: p.label,
          value: formatBytes(p.bytes),
          width: (100 * p.bytes) / scale,
          colour: p.colour,
          free: p.free,
        }));
}

function memoryLines(report: SystemHealthReport, withProcesses: boolean): MemoryLine[] {
  const { host_total: host, vm_allocated: allocated } = report.memory;
  const resident: [string, number | null][] = withProcesses
    ? [
        ['Desktop', report.memory.desktop_resident],
        ['mcp-os', report.memory.mcp_os_resident],
      ]
    : [];
  const processes = resident
    .filter(([, bytes]) => bytes !== null)
    .map(([name, bytes]) => `${name} ${formatBytes(bytes ?? 0)}`)
    .join(' · ');
  const lines: MemoryLine[] = [
    { label: 'Host RAM', value: host !== null ? formatBytes(host) : '' },
    { label: 'VM allocation', value: allocated !== null ? formatBytes(allocated) : '' },
    { label: 'Speedwave on the host', value: processes },
  ];
  return lines.filter((line) => line.value !== '');
}

function vmProcessNote(resident: number | null): string | null {
  return resident === null
    ? null
    : `On the host the VM process holds ${formatBytes(resident)}. The VM does not hand freed memory back right away, so this can be higher than the usage inside the VM.`;
}
