import { ChangeDetectionStrategy, Component, inject } from '@angular/core';
import { ProjectStateService } from '../services/project-state.service';
import { ProjectPillComponent } from '../project-switcher/project-pill.component';
import { BrowserIntegrationComponent } from '../integrations/browser-integration/browser-integration.component';
import { RecreateOnDirective } from '../shared/recreate-on.directive';

/** Browser page: the browser integration of the active project. */
@Component({
  selector: 'app-browser-view',
  imports: [ProjectPillComponent, BrowserIntegrationComponent, RecreateOnDirective],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'flex h-full flex-1' },
  template: `
    <app-browser-integration
      *appRecreateOn="projectState.activeProject()"
      [project]="projectState.activeProject()"
    >
      <div browserHeading>
        <h1 class="text-lg font-semibold" data-testid="browser-view-title">Browser</h1>
        <p class="mt-0.5 text-[13px] text-[var(--ink-mute)]" data-testid="browser-view-lede">
          The agent works in your Chrome, in the tabs you share with it.
        </p>
      </div>
      <app-project-pill browserProject />
    </app-browser-integration>
  `,
})
export class BrowserViewComponent {
  protected readonly projectState = inject(ProjectStateService);
}
