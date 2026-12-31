import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
} from '@angular/core';
import { RouterLink } from '@angular/router';
import { FeatureFlagsService } from '../../../services/feature-flags.service';
import { LlmPairsService } from '../../../services/llm-pairs.service';
import { LoggerService } from '../../../services/logger.service';

/** Button before the model button that shows the tab's harness and lists the others. */
@Component({
  selector: 'app-harness-selector',
  imports: [RouterLink],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { '(document:keydown.escape)': 'open.set(false)' },
  template: `
    @if (visible()) {
      <div class="relative inline-flex items-center">
        <button
          type="button"
          data-testid="composer-harness-badge"
          class="hidden text-[var(--ink-dim)] hover:underline md:inline disabled:cursor-not-allowed disabled:opacity-50 disabled:no-underline"
          [disabled]="streaming()"
          [attr.title]="streaming() ? 'Harness locked while a turn is streaming' : 'Change harness'"
          (click)="open.set(!open())"
        >
          {{ currentName() }}
        </button>
        @if (open()) {
          <button
            type="button"
            aria-label="Close harness list"
            tabindex="-1"
            class="fixed inset-0 z-30 cursor-default"
            (click)="open.set(false)"
          ></button>
          <div
            class="absolute bottom-full left-0 z-40 mb-2 w-80 overflow-hidden rounded border border-[var(--line-strong)] bg-[var(--bg-1)] py-1 shadow-[0_16px_40px_rgba(0,0,0,0.5)]"
            role="dialog"
          >
            @for (choice of choices(); track choice.slug) {
              <div class="px-3 py-1.5">
                <button
                  type="button"
                  class="mono hover-bg flex w-full items-center justify-between gap-2 text-left text-[11px] text-[var(--ink)] disabled:cursor-not-allowed disabled:opacity-50"
                  [attr.data-testid]="'harness-option-' + choice.slug"
                  [disabled]="choice.models.length === 0"
                  (click)="select(choice.slug)"
                >
                  <span class="flex items-center gap-2">
                    {{ choice.name }}
                    @if (choice.experimental) {
                      <span
                        class="rounded border border-[var(--line-strong)] px-1 text-[9px] uppercase tracking-wide text-[var(--ink-mute)]"
                        >experimental</span
                      >
                    }
                  </span>
                  <small class="text-[var(--ink-mute)]">
                    @if (choice.models.length > 0) {
                      {{ choice.models.length }} models
                    } @else {
                      {{ choice.unavailable?.reason }}
                    }
                  </small>
                </button>
                @if (choice.models.length === 0) {
                  <a
                    class="mono text-[10.5px] text-[var(--teal)] hover:underline"
                    [attr.data-testid]="'harness-add-configuration-' + choice.slug"
                    [routerLink]="['/projects', projectId(), 'llm']"
                    (click)="open.set(false)"
                    >add configuration</a
                  >
                }
              </div>
            }
            <p
              class="mono border-t border-[var(--line)] px-3 pt-2 text-[10.5px] text-[var(--ink-mute)]"
            >
              Changing the harness starts a new chat in this tab.
            </p>
          </div>
        }
      </div>
    }
  `,
})
export class HarnessSelectorComponent {
  private readonly flags = inject(FeatureFlagsService);
  private readonly pairs = inject(LlmPairsService);
  private readonly log = inject(LoggerService);

  readonly projectId = input.required<string>();
  readonly harness = input('');
  readonly streaming = input(false);

  readonly harnessSelected = output<string>();

  protected readonly open = signal(false);

  protected readonly visible = computed(
    () => this.flags.enabled('experimental_harnesses') && this.harness() !== ''
  );
  protected readonly choices = computed(() => this.pairs.choices(this.projectId()));
  protected readonly currentName = computed(
    () => this.choices().find((c) => c.slug === this.harness())?.name ?? this.harness()
  );

  /** Loads the choices of the project the selector shows. */
  constructor() {
    effect(() => {
      const project = this.projectId();
      if (project && this.visible()) {
        this.pairs.load(project).catch((e: unknown) => {
          this.log.warn(`harness selector: load failed: ${e instanceof Error ? e.name : 'error'}`);
        });
      }
    });
  }

  protected select(slug: string): void {
    this.open.set(false);
    if (slug !== this.harness()) this.harnessSelected.emit(slug);
  }
}
