import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  untracked,
} from '@angular/core';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ProjectStateService } from '../../services/project-state.service';
import type { PendingChanges } from '../../models/pending-changes';

interface PendingRow {
  service: string;
  reason: string | null;
  inputs: string[];
}

/** Settings saved but not applied to the running containers, with the button that applies them. */
@Component({
  selector: 'app-pending-changes-bar',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    @if (visible()) {
      <section
        class="flex flex-wrap items-start gap-x-4 gap-y-2 border-b border-[var(--line)] bg-[var(--amber-soft)] px-4 py-2.5 md:px-6"
        data-testid="pending-changes-bar"
        aria-label="Pending changes"
      >
        <div class="min-w-0 flex-1 basis-80 space-y-1.5">
          <p
            class="m-0 text-[12px] font-medium text-[var(--ink)]"
            data-testid="pending-changes-heading"
          >
            Saved settings are not running yet
          </p>
          <p class="m-0 text-[11px] text-[var(--ink-dim)]" data-testid="pending-changes-hint">
            A restart (Apply) is needed for all settings to take effect.
          </p>
          @if (rows().length > 0) {
            <ul
              class="m-0 max-h-[30vh] list-none space-y-1 overflow-y-auto p-0"
              data-testid="pending-changes-list"
            >
              @for (row of rows(); track row.service) {
                <li class="mono text-[11px] leading-snug text-[var(--ink-dim)]">
                  <span class="text-[var(--ink)]">{{ row.service }}</span>
                  @if (row.reason) {
                    <span> · {{ row.reason }}</span>
                  }
                  @if (row.inputs.length > 0) {
                    <span class="block text-[var(--ink-mute)]">{{ row.inputs.join(', ') }}</span>
                  }
                </li>
              }
            </ul>
          }
          @if (note()) {
            <p class="m-0 text-[11px] text-[var(--ink-dim)]" data-testid="pending-changes-note">
              {{ note() }}
            </p>
          }
          @if (staleNotice()) {
            <p
              class="m-0 text-[11px] text-[var(--amber)]"
              data-testid="pending-changes-stale"
              role="status"
            >
              {{ staleNotice() }}
            </p>
          }
          @if (lastError()) {
            <p
              class="mono m-0 break-words text-[11px] text-[var(--red)]"
              data-testid="pending-changes-error"
              role="status"
            >
              {{ lastError() }}
            </p>
          }
        </div>
        <button
          type="button"
          class="mono shrink-0 rounded bg-[var(--accent)] px-4 py-1.5 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
          data-testid="pending-changes-apply"
          [disabled]="!canApply()"
          [attr.aria-busy]="applying()"
          (click)="apply()"
        >
          {{ applying() ? 'Applying…' : 'Apply' }}
        </button>
      </section>
    }
  `,
})
export class PendingChangesBarComponent {
  private readonly pendingChanges = inject(PendingChangesService);
  private readonly projectState = inject(ProjectStateService);

  protected readonly applying = this.pendingChanges.applying;
  protected readonly canApply = this.pendingChanges.canApply;
  protected readonly staleNotice = this.pendingChanges.staleNotice;
  protected readonly rows = computed(() => rowsOf(this.pendingChanges.pending()));
  protected readonly note = computed(() => this.pendingChanges.pending()?.plan.note ?? null);
  protected readonly lastError = computed(
    () => this.pendingChanges.pending()?.last_apply_error ?? null
  );
  protected readonly visible = computed(
    () =>
      this.rows().length > 0 ||
      this.lastError() !== null ||
      this.staleNotice() !== null ||
      this.applying()
  );

  constructor() {
    effect(() => {
      const project = this.projectState.defaultProject();
      untracked(() => void this.pendingChanges.refresh(project));
    });
  }

  protected apply(): void {
    void this.pendingChanges.apply();
  }
}

function rowsOf(pending: PendingChanges | null): PendingRow[] {
  const rows = new Map<string, PendingRow>();
  for (const s of pending?.plan.services ?? []) {
    if (s.restart_needed) {
      rows.set(s.service, { service: s.service, reason: s.restart_needed.reason, inputs: [] });
    }
  }
  for (const c of pending?.plan.changes ?? []) {
    const row = rows.get(c.service) ?? { service: c.service, reason: null, inputs: [] };
    row.inputs.push(c.input);
    rows.set(c.service, row);
  }
  return [...rows.values()];
}
