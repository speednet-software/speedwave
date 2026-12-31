import { ChangeDetectionStrategy, Component, inject, output } from '@angular/core';

import { FeatureFlagsService } from '../../services/feature-flags.service';
import type { FeatureFlag } from '../../models/feature-flags';
import { ToggleComponent } from '../../shared/toggle.component';

interface FlagText {
  label: string;
  hint: string;
}

const FLAG_TEXT: Record<FeatureFlag, FlagText> = {
  office: { label: 'Office integration', hint: 'Shows Office in Integrations.' },
  telemetry_settings: { label: 'Telemetry settings', hint: 'Shows the Telemetry section.' },
  browser: { label: 'Browser integration', hint: 'Shows the Browser view.' },
  cli_file_drop: {
    label: 'CLI file drop',
    hint: 'A file dropped on the terminal reaches Claude Code in the CLI.',
  },
  experimental_harnesses: {
    label: 'Experimental harnesses',
    hint: 'Harnesses other than Claude Code and the configurations only they accept.',
  },
};

/** Settings → Experimental features (ADR-058): one switch per feature flag, effective at once. */
@Component({
  selector: 'app-experimental-section',
  imports: [ToggleComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    <section
      id="section-experimental"
      class="border-t border-[var(--line)] pt-6"
      data-testid="settings-section-experimental"
    >
      <h2 class="view-title view-title-section text-[var(--ink)]">Experimental features</h2>
      <p class="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-dim)]">
        Features still in development. A switch takes effect at once.
      </p>

      @for (row of rows; track row.flag) {
        <div class="mt-4 flex items-center justify-between gap-3">
          <div>
            <div class="text-[12px] text-[var(--ink)]">{{ row.label }}</div>
            <div class="text-[11px] text-[var(--ink-mute)]">{{ row.hint }}</div>
          </div>
          <app-toggle
            [testId]="'experimental-' + row.flag + '-toggle'"
            [ariaLabel]="row.label"
            [checked]="flags.enabled(row.flag)"
            (changed)="onToggle(row.flag, $event)"
          />
        </div>
      }
    </section>
  `,
})
export class ExperimentalSectionComponent {
  readonly errorOccurred = output<string>();

  readonly rows = (Object.keys(FLAG_TEXT) as FeatureFlag[]).map((flag) => ({
    flag,
    ...FLAG_TEXT[flag],
  }));
  protected readonly flags = inject(FeatureFlagsService);

  /**
   * Saves one flag; a failed save puts the switch back and reports the error.
   * @param flag - The flag that changed.
   * @param event - The toggle's change event.
   * @returns Resolves once the save has finished.
   */
  async onToggle(flag: FeatureFlag, event: Event): Promise<void> {
    const box = event.target as HTMLInputElement;
    try {
      await this.flags.set(flag, box.checked);
    } catch (e: unknown) {
      box.checked = this.flags.enabled(flag);
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }
}
