import type { PendingChanges } from '../models/pending-changes';

export const SETTLED_PENDING_CHANGES: PendingChanges = {
  plan: {
    id: 'settled',
    stack_running: true,
    note: null,
    services: [],
    changes: [],
    provider_pending: false,
  },
  last_apply_error: null,
};
