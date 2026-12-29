import { ChangeDetectionStrategy, Component, computed, inject } from '@angular/core';
import { ModalOverlayComponent } from '../shell/modal-overlay/modal-overlay.component';
import { SettingsDirtyService } from './settings-dirty.service';

/** Leave prompt shown while a Save-gated section has unsaved edits. */
@Component({
  selector: 'app-unsaved-changes-modal',
  imports: [ModalOverlayComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <app-modal-overlay
      [open]="dirty.promptOpen()"
      kicker="⚠ unsaved changes"
      kickerColor="amber"
      modalTitle="Unsaved changes"
      [body]="body()"
      primaryLabel="save"
      secondaryLabel=""
      tertiaryLabel="discard"
      [showClose]="true"
      testId="settings-unsaved-modal"
      primaryTestId="unsaved-save-btn"
      tertiaryTestId="unsaved-discard-btn"
      closeTestId="unsaved-close-btn"
      (primary)="dirty.resolvePrompt('save')"
      (tertiary)="dirty.resolvePrompt('discard')"
      (closed)="dirty.resolvePrompt('stay')"
    />
  `,
})
export class UnsavedChangesModalComponent {
  protected readonly dirty = inject(SettingsDirtyService);

  protected readonly body = computed(() => {
    const names = this.dirty.dirtySectionNames();
    return names.length
      ? `Unsaved changes in: ${names.join(', ')}. Save before leaving?`
      : 'Unsaved changes. Save before leaving?';
  });
}
