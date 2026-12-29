import { describe, it, expect, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { ProjectPillComponent } from './project-pill.component';
import { TauriService } from '../services/tauri.service';
import { UiStateService } from '../services/ui-state.service';
import { MockTauriService } from '../testing/mock-tauri.service';

describe('ProjectPillComponent', () => {
  let fixture: ComponentFixture<ProjectPillComponent>;
  let ui: UiStateService;

  beforeEach(async () => {
    await TestBed.configureTestingModule({
      imports: [ProjectPillComponent],
      providers: [{ provide: TauriService, useValue: new MockTauriService() }],
    }).compileComponents();
    fixture = TestBed.createComponent(ProjectPillComponent);
    ui = TestBed.inject(UiStateService);
    fixture.detectChanges();
  });

  it('opens the switcher under the bottom edge of the pill', () => {
    const pill: HTMLButtonElement = fixture.nativeElement.querySelector(
      '[data-testid="project-pill"]'
    );
    pill.getBoundingClientRect = () => ({ bottom: 150 }) as DOMRect;
    pill.click();
    expect(ui.projectSwitcherOpen()).toBe(true);
    expect(ui.projectSwitcherTop()).toBe(154);
  });
});
