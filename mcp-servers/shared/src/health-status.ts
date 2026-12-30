/**
 * Connection status tracking for MCP workers with external dependencies: each holds one
 * `ConnectionStatusTracker` exposing {@link HealthStatus} via `getHealthStatus()`.
 * @module shared/health-status
 */

/** Connection state for a worker's external dependency. */
export type ConnectionStatus = 'unknown' | 'ok' | 'failed';

/** Health snapshot exposed by every worker with external dependencies. */
export interface HealthStatus {
  /** Current connection state to the external service. */
  connection: ConnectionStatus;
  /** Last connection error message, or null when healthy / unknown. */
  connectionError: string | null;
  /** Optional token-save error for SharePoint (ADR-060); only workers owning a TokenManager set it. */
  tokenSaveError?: string | null;
}

/** Tracks the connection status of one external dependency. */
export class ConnectionStatusTracker {
  private _status: ConnectionStatus = 'unknown';
  private _error: string | null = null;

  /** Mark the connection as healthy and clear any error. */
  setOk(): void {
    this._status = 'ok';
    this._error = null;
  }

  /**
   * Mark the connection as failed.
   * @param err - The failure reason.
   */
  setFailed(err: unknown): void {
    this._status = 'failed';
    this._error = err instanceof Error ? err.message : String(err);
  }

  /** Current connection status. */
  getStatus(): ConnectionStatus {
    return this._status;
  }

  /** Build a {@link HealthStatus} snapshot. */
  getHealth(): HealthStatus {
    return {
      connection: this._status,
      connectionError: this._error,
    };
  }
}
