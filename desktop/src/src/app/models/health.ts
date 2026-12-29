/** Connection status of the IDE bridge WebSocket proxy. */
export interface BridgeStatus {
  port: number;
  upstream_ide: string | null;
  upstream_port: number | null;
}

/** Health status of the Lima/WSL2 virtual machine. */
export interface VmHealth {
  running: boolean;
  vm_type: string;
}

/** Health status of the mcp-os host worker process. */
export interface McpOsHealth {
  running: boolean;
}

/** An IDE instance detected on the host for bridge proxying. */
export interface DetectedIde {
  ide_name: string;
  port: number | null;
  ws_url: string | null;
}

/** Health status of the IDE bridge including detected upstream IDEs. */
export interface IdeBridgeHealth {
  running: boolean;
  port: number | null;
  ws_url: string | null;
  detected_ides: DetectedIde[];
  /**
   * SSOT for "is an IDE actively connected to the bridge"; `null` means not connected (no IDE selected, selected IDE no longer detected, or config read failed).
   * `port`/`ws_url` above describe the first detected IDE and may differ from `selected_ide` — prefer `selected_ide.{port, ws_url}` when present.
   */
  selected_ide: DetectedIde | null;
}

/** State of the PII NER detector as the host sees it. */
export type PiiNerState = 'stopped' | 'running' | 'loading' | 'ready' | 'failed';

/** The process that holds the PII NER detector: the Desktop app or a CLI session. */
export type PiiNerHolder = { kind: 'desktop' } | { kind: 'cli'; pid: number };

/** Health of the PII NER detector. */
export interface PiiNerHealth {
  state: PiiNerState;
  port: number | null;
  holder: PiiNerHolder | null;
}

/** State of one service of a project stack. */
export type ServiceState = 'running' | 'exited' | 'stopped' | 'not_created';

/** Why a service runs on settings older than the current ones. */
export interface RestartNeeded {
  reason: string;
}

/** Memory a running container uses and may use, in bytes. */
export interface ServiceMemory {
  used: number;
  limit: number;
}

/** One service of a project stack. */
export interface ServiceHealth {
  name: string;
  state: ServiceState;
  exit_code: number | null;
  started_at: string | null;
  finished_at: string | null;
  restart_needed: RestartNeeded | null;
  memory: ServiceMemory | null;
}

/** Sessions that run in a project's `claude` container. */
export interface SessionCounts {
  chat: number;
  cli: number;
}

/** One project stack in the VM. */
export interface ProjectHealth {
  name: string;
  in_config: boolean;
  sessions: SessionCounts | null;
  services: ServiceHealth[];
}

/** Host-side workers. */
export interface HostHealth {
  pii_ner: PiiNerHealth;
  mcp_os: McpOsHealth;
  ide_bridge: IdeBridgeHealth;
}

/** Memory of the host, the VM and the Speedwave processes, in bytes; `null` when unknown. */
export interface MemoryHealth {
  host_total: number | null;
  vm_allocated: number | null;
  vm_used: number | null;
  vm_host_resident: number | null;
  desktop_resident: number | null;
  mcp_os_resident: number | null;
  read_error: string | null;
}

/** Report of `get_system_health`: the VM, the host workers and every project stack. */
export interface SystemHealthReport {
  vm: VmHealth;
  host: HostHealth;
  memory: MemoryHealth;
  read_error: string | null;
  projects: ProjectHealth[];
  mdm_applied: string[];
}
