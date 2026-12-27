import { invokeCommand } from './tauri-invoke';

export interface ServiceHealth {
  name: string;
  state: 'running' | 'exited' | 'stopped' | 'not_created';
  exit_code: number | null;
  started_at: string | null;
  finished_at: string | null;
  restart_needed: { reason: string } | null;
}

export interface ProjectHealth {
  name: string;
  in_config: boolean;
  sessions: { chat: number; cli: number } | null;
  services: ServiceHealth[];
}

export interface SystemHealthReport {
  vm: { running: boolean; vm_type: string };
  host: {
    pii_ner: { state: string; port: number | null; holder: unknown };
    mcp_os: { running: boolean };
    ide_bridge: {
      running: boolean;
      port: number | null;
      ws_url: string | null;
      detected_ides: unknown[];
    };
  };
  read_error: string | null;
  projects: ProjectHealth[];
}

export async function getSystemHealth(): Promise<SystemHealthReport | { error: string }> {
  const result = await invokeCommand<SystemHealthReport>('get_system_health', {});
  return result.ok ? result.value : { error: result.reason };
}

export function projectIsHealthy(report: SystemHealthReport, project: string): boolean {
  const stack = report.projects.find((p) => p.name === project);
  return (
    report.vm.running &&
    report.read_error === null &&
    stack !== undefined &&
    stack.services.some((s) => s.name === 'claude') &&
    stack.services.some((s) => s.name === 'mcp-hub') &&
    stack.services.every((s) => s.state === 'running')
  );
}

export async function waitForHealthy(project: string): Promise<void> {
  let lastObservation = 'no response received';
  try {
    await browser.waitUntil(
      async () => {
        const result = await getSystemHealth();
        if ('error' in result) {
          lastObservation = `Backend error: ${result.error}`;
          return false;
        }
        lastObservation = JSON.stringify(result);
        return projectIsHealthy(result, project);
      },
      { timeout: 120_000, interval: 5_000 }
    );
  } catch {
    throw new Error(
      `Containers for '${project}' not healthy within 120s. Last: ${lastObservation}`
    );
  }
}
