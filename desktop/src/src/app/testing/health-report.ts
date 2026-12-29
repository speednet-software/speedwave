import type {
  ProjectHealth,
  ServiceHealth,
  ServiceState,
  SystemHealthReport,
} from '../models/health';

/**
 * Builds a system health report with a running VM and one project `test`.
 * @param overrides - Fields to replace.
 */
export function makeSystemHealth(overrides: Partial<SystemHealthReport> = {}): SystemHealthReport {
  return {
    vm: { running: true, vm_type: 'Lima' },
    host: {
      pii_ner: { state: 'stopped', port: null, holder: null },
      mcp_os: { running: true },
      ide_bridge: {
        running: true,
        port: null,
        ws_url: null,
        detected_ides: [],
        selected_ide: null,
      },
    },
    read_error: null,
    projects: [makeProject('test')],
    bridges: [],
    mdm_applied: [],
    ...overrides,
  };
}

/**
 * Builds a project stack with running `claude` and `mcp-hub` services unless overridden.
 * @param name - Project name.
 * @param overrides - Fields to replace.
 */
export function makeProject(name: string, overrides: Partial<ProjectHealth> = {}): ProjectHealth {
  return {
    name,
    in_config: true,
    sessions: { chat: 0, cli: 0 },
    services: [makeService('claude'), makeService('mcp-hub')],
    ...overrides,
  };
}

/**
 * Builds a service in the given state with fields that fit it.
 * @param name - Compose service name.
 * @param state - Service state.
 */
export function makeServiceIn(name: string, state: ServiceState): ServiceHealth {
  const fields: Record<ServiceState, Partial<ServiceHealth>> = {
    running: {},
    exited: { state, exit_code: 137, finished_at: '2026-12-27T11:00:00Z' },
    stopped: { state, finished_at: '2026-12-27T11:00:00Z' },
    not_created: { state, started_at: null },
  };
  return makeService(name, fields[state]);
}

/**
 * Builds a service of a project stack, running unless overridden.
 * @param name - Compose service name.
 * @param overrides - Fields to replace.
 */
export function makeService(name: string, overrides: Partial<ServiceHealth> = {}): ServiceHealth {
  return {
    name,
    state: 'running',
    exit_code: null,
    started_at: '2026-12-27T10:00:00Z',
    finished_at: null,
    restart_needed: null,
    ...overrides,
  };
}
