/** Plan of one compose service. */
export interface ServicePlan {
  service: string;
  restart_needed: { reason: string } | null;
}

/** One changed input of one service. */
export interface PlanChange {
  service: string;
  input: string;
}

export const LLM_PROVIDER_INPUT = 'LLM provider';

/** What applying the settings of a project would do. */
export interface PendingPlan {
  id: string;
  stack_running: boolean;
  note: string | null;
  services: ServicePlan[];
  changes: PlanChange[];
}

/** Pending plan and the last failed apply. */
export interface PendingChanges {
  plan: PendingPlan;
  last_apply_error: string | null;
}

/** How an apply ended. */
export type ApplyStatus = 'applied' | 'stale';

/** Result of an apply. */
export interface ApplyOutcome {
  status: ApplyStatus;
  applied: string[];
  note: string | null;
}
