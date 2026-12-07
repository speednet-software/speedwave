import {
  ChangeDetectionStrategy,
  Component,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';

import { TauriService } from '../../services/tauri.service';
import {
  getSlackMessageFooter,
  setSlackMessageFooter,
} from '../../services/tauri-commands.generated';
import { SlackMessageFooterView } from '../../models/integration';
import { errorText } from '../../shared/error-text';

/** Checkbox for the footer under agent messages in Slack. */
@Component({
  selector: 'app-slack-message-footer',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    @let current = view();
    @if (current !== null) {
      <div
        class="m-3 rounded border border-[var(--line)] p-3 text-sm"
        data-testid="slack-message-footer"
      >
        <label class="flex items-center gap-3">
          <input
            type="checkbox"
            [checked]="current.enabled"
            [disabled]="current.locked_by_org || busy()"
            (change)="onToggle($event)"
            data-testid="slack-message-footer-checkbox"
          />
          <span class="text-[var(--ink)]">Footer under agent messages</span>
        </label>
        @if (current.locked_by_org) {
          <p
            class="mt-1 text-[11px] text-[var(--ink-mute)]"
            data-testid="slack-message-footer-locked-note"
          >
            Set by your organization. It cannot be changed here.
          </p>
        }
        @if (error()) {
          <p
            class="mt-2 text-[12px] text-red-300"
            role="alert"
            data-testid="slack-message-footer-error"
          >
            {{ error() }}
          </p>
        }
      </div>
    }
  `,
})
export class SlackMessageFooterComponent {
  readonly project = input<string | null>(null);

  protected readonly view = signal<SlackMessageFooterView | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');

  private readonly tauri = inject(TauriService);

  /** Reloads the setting when the project changes. */
  constructor() {
    effect(() => {
      const project = this.project();
      untracked(() => {
        this.view.set(null);
        this.error.set('');
        if (project) void this.load(project);
      });
    });
  }

  protected async onToggle(event: Event): Promise<void> {
    const enabled = (event.target as HTMLInputElement).checked;
    const project = this.project();
    if (!project) return;
    this.busy.set(true);
    this.error.set('');
    try {
      const next = await setSlackMessageFooter<SlackMessageFooterView>(this.tauri, {
        project,
        enabled,
      });
      if (this.project() === project && next) this.view.set(next);
    } catch (e: unknown) {
      (event.target as HTMLInputElement).checked = !enabled;
      this.error.set(errorText(e));
      await this.load(project);
    } finally {
      this.busy.set(false);
    }
  }

  private async load(project: string): Promise<void> {
    try {
      const next = await getSlackMessageFooter<SlackMessageFooterView>(this.tauri, { project });
      if (this.project() === project && next) this.view.set(next);
    } catch (e: unknown) {
      this.error.set(errorText(e));
    }
  }
}
