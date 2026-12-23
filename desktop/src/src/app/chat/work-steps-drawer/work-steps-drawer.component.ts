import { A11yModule } from '@angular/cdk/a11y';
import { Overlay, OverlayRef } from '@angular/cdk/overlay';
import { TemplatePortal } from '@angular/cdk/portal';
import {
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  Injector,
  TemplateRef,
  ViewContainerRef,
  afterNextRender,
  computed,
  effect,
  inject,
  input,
  output,
  untracked,
  viewChild,
} from '@angular/core';
import { filter } from 'rxjs/operators';
import { IconComponent } from '../../shared/icon.component';
import { NO_AGENT_VIEWS, type AgentView } from '../agents/agents';
import { NO_WORKFLOW_VIEWS, type WorkflowView } from '../agents/workflows';
import { ThinkingBlockComponent } from '../blocks/thinking-block.component';
import { ToolBlockComponent } from '../blocks/tool-block.component';
import {
  isFailedStep,
  workStepsLabel,
  type WorkStepBlock,
  type WorkStepsGroup,
  type WorkStepsLabel,
} from '../blocks/work-steps';

/** Right overlay drawer listing the steps of one work-steps group. */
@Component({
  selector: 'app-work-steps-drawer',
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [A11yModule, IconComponent, ThinkingBlockComponent, ToolBlockComponent],
  template: `
    <ng-template #content>
      @let current = group();
      @if (current) {
        <div
          class="flex h-full w-[28rem] max-w-full flex-col border-l border-[var(--line)] bg-[var(--bg-1)]"
          role="complementary"
          aria-label="Work steps"
          data-testid="work-steps-drawer"
          cdkTrapFocus
        >
          <div class="flex h-11 items-center gap-2 border-b border-[var(--line)] px-3">
            <span class="mono text-[11px] text-[var(--ink-mute)]">work steps</span>
            <span class="pill" data-testid="work-steps-drawer-count">
              <span>{{ header().text }}</span>
              @if (header().errors) {
                <span>·</span>
                <span class="text-red-400">{{ header().errors }}</span>
              }
            </span>
            <button
              type="button"
              class="ml-auto text-[var(--ink-mute)] hover:text-[var(--ink)]"
              data-testid="work-steps-drawer-close"
              aria-label="Close work steps"
              (click)="closed.emit()"
            >
              <app-icon name="x" class="h-4 w-4" />
            </button>
          </div>
          <div class="flex-1 overflow-y-auto px-3 py-1" data-testid="work-steps-drawer-body">
            @for (block of current.blocks; track rowId(block, $index)) {
              @if (block.type === 'tool_use') {
                <div [attr.data-first-error]="block.tool.tool_id === firstErrorId() ? '' : null">
                  <app-tool-block
                    [tool]="block.tool"
                    [agent]="agents().get(block.tool.tool_id) ?? null"
                    [workflow]="workflows().get(block.tool.tool_id) ?? null"
                    [collapsedDefault]="!(focusError() && block.tool.tool_id === firstErrorId())"
                  />
                </div>
              } @else {
                <app-thinking-block
                  [content]="block.content"
                  [collapsedDefault]="block.collapsed"
                />
              }
            }
          </div>
        </div>
      }
    </ng-template>
  `,
})
export class WorkStepsDrawerComponent {
  readonly group = input<WorkStepsGroup | null>(null);
  readonly focusError = input(false);
  readonly agents = input<ReadonlyMap<string, AgentView>>(NO_AGENT_VIEWS);
  readonly workflows = input<ReadonlyMap<string, WorkflowView>>(NO_WORKFLOW_VIEWS);
  readonly closed = output<void>();

  protected readonly firstErrorId = computed<string | null>(() => {
    const failed = this.group()?.blocks.find(isFailedStep);
    return failed?.type === 'tool_use' ? failed.tool.tool_id : null;
  });

  protected readonly header = computed<WorkStepsLabel>(() => {
    const group = this.group();
    return group === null ? { text: '', errors: '' } : workStepsLabel(group);
  });

  private readonly content = viewChild.required<TemplateRef<unknown>>('content');
  private readonly overlay = inject(Overlay);
  private readonly viewContainerRef = inject(ViewContainerRef);
  private readonly injector = inject(Injector);
  private overlayRef: OverlayRef | null = null;
  private scrolledCount = 0;

  /** Wires the overlay and scroll effects. */
  constructor() {
    effect(() => {
      if (this.group() !== null) this.openOverlay();
      else this.closeOverlay();
    });
    effect(() => {
      const group = this.group();
      if (group === null) return;
      const { stepCount } = group;
      untracked(() => afterNextRender(() => this.scrollTo(stepCount), { injector: this.injector }));
    });
    inject(DestroyRef).onDestroy(() => this.closeOverlay());
  }

  protected rowId(block: WorkStepBlock, index: number): string {
    return block.type === 'tool_use' ? block.tool.tool_id : `thinking-${index}`;
  }

  private openOverlay(): void {
    if (this.overlayRef !== null) return;
    const overlayRef = this.overlay.create({
      positionStrategy: this.overlay.position().global().right('0').top('0'),
      height: '100%',
      hasBackdrop: true,
      backdropClass: 'cdk-overlay-dark-backdrop',
      panelClass: ['drawer-panel', 'work-steps-drawer-panel'],
      scrollStrategy: this.overlay.scrollStrategies.block(),
    });
    overlayRef.attach(new TemplatePortal(this.content(), this.viewContainerRef));
    overlayRef.backdropClick().subscribe(() => this.closed.emit());
    overlayRef
      .keydownEvents()
      .pipe(filter((e) => e.key === 'Escape'))
      .subscribe((e) => {
        e.preventDefault();
        e.stopPropagation();
        this.closed.emit();
      });
    this.overlayRef = overlayRef;
  }

  private closeOverlay(): void {
    if (this.overlayRef === null) return;
    this.overlayRef.dispose();
    this.overlayRef = null;
    this.scrolledCount = 0;
  }

  private scrollTo(stepCount: number): void {
    const body = this.overlayRef?.overlayElement.querySelector<HTMLElement>(
      '[data-testid="work-steps-drawer-body"]'
    );
    if (!body) return;
    const opening = this.scrolledCount === 0;
    if (!opening && stepCount <= this.scrolledCount) return;
    this.scrolledCount = stepCount;
    const failed = opening && this.focusError() ? body.querySelector('[data-first-error]') : null;
    if (failed) failed.scrollIntoView?.({ block: 'center' });
    else body.scrollTop = body.scrollHeight;
  }
}
