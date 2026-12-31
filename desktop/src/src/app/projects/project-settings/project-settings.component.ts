import { ChangeDetectionStrategy, Component, effect, inject, input, signal } from '@angular/core';
import { RouterLink } from '@angular/router';
import { PendingChangesService } from '../../services/pending-changes.service';
import { IntegrationsComponent } from '../../integrations/integrations.component';
import { IdeBridgeComponent } from '../../integrations/ide-bridge/ide-bridge.component';
import { PluginsComponent } from '../../plugins/plugins.component';
import { PluginDetailComponent } from '../../plugins/plugin-detail/plugin-detail.component';
import { RecreateOnDirective } from '../../shared/recreate-on.directive';
import { AccessSectionComponent } from '../../settings/access-section/access-section.component';
import { LlmConfigurationsComponent } from '../../settings/llm-configurations/llm-configurations.component';
import { SecuritySectionComponent } from '../../settings/security-section/security-section.component';
import { ProjectGeneralComponent } from '../project-general/project-general.component';
import { PROJECT_SECTIONS, type ProjectSection } from '../project-sections';

/** Settings of one project: subsection tabs and the shown subsection. */
@Component({
  selector: 'app-project-settings',
  imports: [
    RouterLink,
    AccessSectionComponent,
    IdeBridgeComponent,
    IntegrationsComponent,
    LlmConfigurationsComponent,
    PluginDetailComponent,
    PluginsComponent,
    ProjectGeneralComponent,
    RecreateOnDirective,
    SecuritySectionComponent,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block min-w-0 flex-1 overflow-y-auto p-4 md:p-6' },
  template: `
    <div class="mx-auto max-w-3xl">
      <div
        class="mb-4 flex gap-0.5 overflow-x-auto border-b border-[var(--line)]"
        role="tablist"
        aria-label="Project settings"
      >
        @for (entry of sections; track entry.id) {
          <a
            role="tab"
            class="-mb-px whitespace-nowrap border-b-2 px-2.5 py-2 text-[12.5px] font-medium"
            [class]="
              entry.id === section()
                ? 'border-[var(--accent)] text-[var(--ink)]'
                : 'border-transparent text-[var(--ink-mute)] hover:text-[var(--ink)]'
            "
            [routerLink]="['/projects', project(), entry.id]"
            [attr.aria-selected]="entry.id === section()"
            [attr.data-testid]="'project-tab-' + entry.id"
            >{{ entry.label }}</a
          >
        }
      </div>

      @if (error()) {
        <div
          class="mb-4 rounded ring-1 ring-red-500/40 bg-red-500/[0.06] px-3 py-2 text-[12px] text-red-300"
          data-testid="project-settings-error"
          role="alert"
        >
          {{ error() }}
        </div>
      }

      <ng-container *appRecreateOn="project()">
        @switch (section()) {
          @case ('general') {
            <app-project-general [project]="project()" />
          }
          @case ('llm') {
            <app-llm-configurations
              [project]="project()"
              [signInTo]="signInTo()"
              (errorOccurred)="error.set($event)"
            />
          }
          @case ('security') {
            <div class="space-y-8">
              <app-security-section [project]="project()" (errorOccurred)="error.set($event)" />
              <app-access-section [project]="project()" (errorOccurred)="error.set($event)" />
            </div>
          }
          @case ('integrations') {
            <app-integrations [project]="project()" />
          }
          @case ('plugins') {
            @if (slug(); as pluginSlug) {
              <app-plugin-detail [project]="project()" [slug]="pluginSlug" />
            } @else {
              <app-plugins [project]="project()" />
            }
          }
          @case ('ide') {
            <app-ide-bridge [project]="project()" />
          }
        }
      </ng-container>
    </div>
  `,
})
export class ProjectSettingsComponent {
  readonly project = input.required<string>();
  readonly section = input.required<ProjectSection>();
  readonly slug = input<string | null>(null);
  readonly signInTo = input<string | null>(null);

  protected readonly sections = PROJECT_SECTIONS;
  protected readonly error = signal('');

  private readonly pendingChanges = inject(PendingChangesService);

  constructor() {
    effect((onCleanup) => {
      const project = this.project();
      this.pendingChanges.follow(project);
      onCleanup(() => this.pendingChanges.unfollow(project));
    });
  }
}
