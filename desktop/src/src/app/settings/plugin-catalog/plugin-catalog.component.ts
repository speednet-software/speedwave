import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  output,
  signal,
  untracked,
} from '@angular/core';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ProjectStateService } from '../../services/project-state.service';
import { TauriService } from '../../services/tauri.service';
import { getPlugins, removePlugin } from '../../services/tauri-commands.generated';
import type { PluginsResponse } from '../../models/plugin';
import { IconComponent } from '../../shared/icon.component';

interface CatalogRow {
  readonly slug: string;
  readonly name: string;
  readonly version: string;
  readonly enabledIn: number;
}

/** Plugin catalog of the app: installed plugins, where they are enabled, and their removal. */
@Component({
  selector: 'app-plugin-catalog',
  imports: [IconComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    <section id="section-plugin-catalog" data-testid="settings-section-plugin-catalog">
      <h2 class="view-title view-title-section text-[var(--ink)]">Plugin catalog</h2>
      <p class="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-dim)]">
        Plugins are installed once for this computer. Each project turns them on or off in its own
        settings.
      </p>

      @if (rows().length === 0) {
        <p class="mono mt-4 text-[12px] text-[var(--ink-mute)]" data-testid="plugin-catalog-empty">
          No plugins installed.
        </p>
      } @else {
        <div class="mt-4 divide-y divide-[var(--line)] rounded border border-[var(--line)]">
          @for (row of rows(); track row.slug) {
            <div class="px-4 py-2.5" [attr.data-testid]="'plugin-catalog-row-' + row.slug">
              <div class="flex items-center gap-3">
                <span class="mono text-[13px] text-[var(--ink)]">{{ row.name }}</span>
                <span class="mono text-[11px] text-[var(--ink-mute)]">v{{ row.version }}</span>
                <span
                  class="mono ml-auto text-[11.5px] text-[var(--ink-dim)]"
                  [attr.data-testid]="'plugin-catalog-count-' + row.slug"
                  >{{ countLabel(row) }}</span
                >
                <button
                  type="button"
                  class="flex-none p-0.5 text-[var(--ink-mute)] hover:text-red-300"
                  [attr.aria-label]="'Remove ' + row.name"
                  [attr.data-testid]="'plugin-catalog-remove-' + row.slug"
                  [disabled]="removing() !== null"
                  (click)="pendingRemoval.set(row.slug)"
                >
                  <app-icon name="trash" class="h-3.5 w-3.5" />
                </button>
              </div>
              @if (pendingRemoval() === row.slug) {
                <div
                  class="mt-2 rounded border border-red-500/35 bg-red-500/[0.06] px-2.5 py-2 text-[11.5px] text-[var(--ink-dim)]"
                  role="alertdialog"
                  [attr.aria-label]="'Confirm remove ' + row.name"
                  [attr.data-testid]="'plugin-catalog-confirm-' + row.slug"
                >
                  <p [attr.data-testid]="'plugin-catalog-confirm-text-' + row.slug">
                    {{ removalMessage(row) }}
                  </p>
                  <div class="mt-2 flex gap-2">
                    <button
                      type="button"
                      class="mono rounded border border-red-500/40 px-2 py-0.5 text-[11px] text-red-300 hover:bg-red-500/10"
                      [attr.data-testid]="'plugin-catalog-confirm-yes-' + row.slug"
                      (click)="confirmRemoval(row.slug)"
                    >
                      Remove
                    </button>
                    <button
                      type="button"
                      class="mono rounded border border-[var(--line)] px-2 py-0.5 text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
                      [attr.data-testid]="'plugin-catalog-confirm-no-' + row.slug"
                      (click)="pendingRemoval.set(null)"
                    >
                      Cancel
                    </button>
                  </div>
                </div>
              }
            </div>
          }
        </div>
      }
    </section>
  `,
})
export class PluginCatalogComponent {
  readonly errorOccurred = output<string>();

  protected readonly rows = signal<readonly CatalogRow[]>([]);
  protected readonly pendingRemoval = signal<string | null>(null);
  protected readonly removing = signal<string | null>(null);

  private readonly tauri = inject(TauriService);
  private readonly projectState = inject(ProjectStateService);
  private readonly pendingChanges = inject(PendingChangesService);
  private readonly projectCount = computed(() => this.projectState.projects().length);

  constructor() {
    effect(() => {
      const names = this.projectState.projects().map((project) => project.name);
      untracked(() => void this.load(names));
    });
  }

  protected countLabel(row: CatalogRow): string {
    const total = this.projectCount();
    return `${row.enabledIn} of ${total} ${total === 1 ? 'project' : 'projects'}`;
  }

  protected removalMessage(row: CatalogRow): string {
    const scope =
      row.enabledIn === 0
        ? 'It is not enabled in any project.'
        : `It is enabled in ${row.enabledIn} ${row.enabledIn === 1 ? 'project' : 'projects'}. Removing it removes it from all projects.`;
    return `Remove ${row.name} from this computer? ${scope}`;
  }

  protected async confirmRemoval(slug: string): Promise<void> {
    this.pendingRemoval.set(null);
    this.removing.set(slug);
    this.errorOccurred.emit('');
    try {
      await removePlugin(this.tauri, { slug });
      void this.pendingChanges.refresh();
      await this.load(this.projectState.projects().map((project) => project.name));
    } catch (err) {
      this.errorOccurred.emit(err instanceof Error ? err.message : String(err));
    } finally {
      this.removing.set(null);
    }
  }

  private async load(projects: readonly string[]): Promise<void> {
    try {
      const responses = await Promise.all(
        projects.map((project) => getPlugins<PluginsResponse>(this.tauri, { project }))
      );
      this.rows.set(buildRows(responses));
    } catch (err) {
      this.errorOccurred.emit(err instanceof Error ? err.message : String(err));
    }
  }
}

function buildRows(responses: readonly PluginsResponse[]): readonly CatalogRow[] {
  const bySlug = new Map<string, CatalogRow>();
  for (const response of responses) {
    for (const plugin of response.plugins) {
      const known = bySlug.get(plugin.slug);
      bySlug.set(plugin.slug, {
        slug: plugin.slug,
        name: known?.name ?? plugin.name,
        version: known?.version ?? plugin.version,
        enabledIn: (known?.enabledIn ?? 0) + (plugin.enabled ? 1 : 0),
      });
    }
  }
  return Array.from(bySlug.values());
}
