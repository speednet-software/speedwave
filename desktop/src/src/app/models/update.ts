import { TauriService } from '../services/tauri.service';
import { checkForUpdate } from '../services/tauri-commands.generated';
import { formatBytes } from '../shared/format-bytes';

/** Metadata for an available application update from GitHub Releases. */
export interface UpdateInfo {
  version: string;
  body: string | null;
  date: string | null;
  is_critical: boolean;
}

/** Tagged result of `check_for_update`; mirrors Rust `updater::UpdateCheckOutcome` (serde tag "kind", snake_case). */
export type UpdateCheckOutcome =
  { kind: 'up_to_date' } | ({ kind: 'update_available' } & UpdateInfo);

export const UPDATE_DOWNLOAD_PROGRESS_EVENT = 'update_download_progress';

/** Mirrors Rust `updater::UpdateInstallPhase` (serde snake_case). */
export type UpdateInstallPhase = 'downloading' | 'installing';

/** Mirrors Rust `updater::UpdateDownloadProgress`. */
export interface UpdateDownloadProgress {
  downloaded: number;
  total: number | null;
  phase: UpdateInstallPhase;
}

/** Payload of `UPDATE_DOWNLOAD_PROGRESS_EVENT`: the latest progress, or null once an install failed. */
export type UpdateDownloadProgressEvent = UpdateDownloadProgress | null;

/**
 * Whole percent of the download, or null while the server has not said how large it is.
 * @param progress - The latest progress event.
 */
export function downloadProgressPercent(progress: UpdateDownloadProgress): number | null {
  if (progress.phase === 'installing') return 100;
  if (progress.total === null || progress.total <= 0) return null;
  return Math.min(100, Math.floor((progress.downloaded / progress.total) * 100));
}

/**
 * Status line for the progress bar: percent and sizes while downloading, the restart notice once installing.
 * @param progress - The latest progress event.
 */
export function downloadProgressText(progress: UpdateDownloadProgress): string {
  if (progress.phase === 'installing') return 'installing, the app will restart...';
  const percent = downloadProgressPercent(progress);
  if (percent === null || progress.total === null) {
    return `downloading ${formatBytes(progress.downloaded)}`;
  }
  return `downloading ${percent}% (${formatBytes(progress.downloaded)} / ${formatBytes(progress.total)})`;
}

/** Mirrors Rust `speedwave_runtime::update_channel::UpdateChannel`. */
export type UpdateChannel = 'stable' | 'beta';

/** Channels in the order the Updates section lists them. */
export const UPDATE_CHANNELS: readonly UpdateChannel[] = ['stable', 'beta'] as const;

/** User-configurable auto-update check preferences. */
export interface UpdateSettings {
  auto_check: boolean;
  check_interval_hours: number;
  channel?: UpdateChannel;
}

/**
 * Re-checks for an update after a failed install, used by both the banner and the Settings
 * update section to recover from a version that changed mid-install.
 * @param tauri - Service used to invoke `check_for_update`.
 * @param triedVersion - The version the failed install attempted.
 * @returns The newer version string, or null when the re-check reports the same version,
 *   up to date, or fails outright.
 */
export async function recheckNewerVersion(
  tauri: TauriService,
  triedVersion: string
): Promise<string | null> {
  try {
    const outcome = await checkForUpdate<UpdateCheckOutcome>(tauri);
    if (outcome.kind === 'update_available' && outcome.version !== triedVersion) {
      return outcome.version;
    }
  } catch {}
  return null;
}

/**
 * Builds the UI copy for the version `recheckNewerVersion` found.
 * @param version - The newer version string.
 */
export function newerVersionNoticeText(version: string): string {
  return `A newer version v${version} is available`;
}

/** A configured project entry from ~/.speedwave/config.json. */
export interface ProjectEntry {
  name: string;
  dir: string;
}

/** Response from the list_projects Tauri command. */
export interface ProjectList {
  projects: ProjectEntry[];
  active_project: string | null;
}

/** Result of a container update operation (rebuild + recreate). */
export interface ContainerUpdateResult {
  success: boolean;
  images_rebuilt: number;
  containers_recreated: number;
  error: string | null;
}

/** Reconcile phase names — must match Rust BundleReconcilePhase serde(rename_all = "snake_case"). */
export type BundleReconcilePhase =
  'pending' | 'resources_synced' | 'images_built' | 'projects_restored' | 'done';

/** Startup reconcile status for applying a newly installed bundle. */
export interface BundleReconcileStatus {
  phase: BundleReconcilePhase;
  in_progress: boolean;
  last_error: string | null;
  pending_running_projects: string[];
  applied_bundle_id: string | null;
}

/** Payload emitted with the `project_switch_failed` Tauri event, with optional CloudStorage failure context. */
export interface ProjectSwitchFailedPayload {
  /** The project name that was active before the failed switch (may be null). */
  project: string | null;
  /** Full error message (may be user-readable or prefix-encoded). */
  error: string;
  /** Structured error kind for frontend routing: `'cloudstorage_tcc_required'` = project dir in CloudStorage with no TCC; `undefined` = generic error, show normal banner. */
  error_kind?: 'cloudstorage_tcc_required';
  /** CloudStorage provider display name (e.g. "OneDrive") when error_kind is set. */
  provider?: string;
  /** Absolute path to the project directory that triggered the TCC failure. */
  project_dir?: string;
}
