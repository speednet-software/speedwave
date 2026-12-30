import { ChangeDetectionStrategy, Component, inject } from '@angular/core';
import { ProjectStateService } from '../services/project-state.service';
import { ProjectSquareComponent } from '../project-switcher/project-square.component';
import { BrowserIntegrationComponent } from '../integrations/browser-integration/browser-integration.component';
import { RecreateOnDirective } from '../shared/recreate-on.directive';

/** Browser page: the browser integration of the default project. */
@Component({
  selector: 'app-browser-view',
  imports: [ProjectSquareComponent, BrowserIntegrationComponent, RecreateOnDirective],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'flex h-full min-w-0 flex-1' },
  template: `
    <section
      class="flex h-full min-w-0 flex-1 flex-col overflow-hidden bg-[var(--bg)] text-[var(--ink)]"
    >
      <header
        class="flex flex-wrap items-start justify-between gap-x-6 gap-y-3 border-b border-[var(--line)] px-6 pb-3.5 pt-4"
        data-testid="browser-header"
      >
        <div class="min-w-0">
          <h1 class="text-lg font-semibold" data-testid="browser-view-title">Browser</h1>
          <p class="mt-0.5 text-[13px] text-[var(--ink-mute)]" data-testid="browser-view-lede">
            The agent works in your browser (Chrome, Edge or Brave), in the tabs you share with it.
          </p>
        </div>
        @if (projectState.defaultProject(); as project) {
          <div
            class="mono flex flex-shrink-0 items-center gap-1.5 pt-1 text-[11px] text-[var(--ink)]"
            data-testid="browser-project"
          >
            <app-project-square [name]="project" />
            <span>{{ project }}</span>
          </div>
        }
      </header>
      <div class="min-w-0 flex-1 overflow-y-auto" data-testid="browser-view-body">
        <app-browser-integration
          *appRecreateOn="projectState.defaultProject()"
          [project]="projectState.defaultProject()"
        />
      </div>
    </section>
  `,
})
export class BrowserViewComponent {
  protected readonly projectState = inject(ProjectStateService);
}
