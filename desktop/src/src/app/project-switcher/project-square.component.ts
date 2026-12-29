import { ChangeDetectionStrategy, Component, computed, input } from '@angular/core';
import { projectInitials, projectSwatch } from './project-identity';

/** Square with the initials and the colour of a project. */
@Component({
  selector: 'app-project-square',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: {
    class:
      'inline-grid flex-none place-items-center rounded-[3px] font-mono font-semibold leading-none text-[var(--on-sw)]',
    '[class]': 'sizeClass()',
    '[style.background]': 'swatch()',
    '[attr.title]': 'name()',
    'aria-hidden': 'true',
    'data-testid': 'project-square',
  },
  template: `{{ initials() }}`,
})
export class ProjectSquareComponent {
  readonly name = input.required<string>();
  readonly size = input<'sm' | 'md'>('md');

  protected readonly initials = computed(() => projectInitials(this.name()));
  protected readonly swatch = computed(() => projectSwatch(this.name()));
  protected readonly sizeClass = computed(() =>
    this.size() === 'sm' ? 'h-3.5 w-3.5 text-[8px]' : 'h-4 w-4 text-[9px]'
  );
}
