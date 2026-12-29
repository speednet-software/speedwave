import { describe, it, expect, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { ChatHeaderComponent } from './chat-header.component';
import { ProjectStateService } from '../../services/project-state.service';
import { TauriService } from '../../services/tauri.service';
import { LoggerService } from '../../services/logger.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { makeMockLogger } from '../../testing/mock-logger';

describe('ChatHeaderComponent', () => {
  let fixture: ComponentFixture<ChatHeaderComponent>;

  beforeEach(async () => {
    await TestBed.configureTestingModule({
      imports: [ChatHeaderComponent],
      providers: [
        { provide: TauriService, useValue: new MockTauriService() },
        { provide: LoggerService, useValue: makeMockLogger() },
      ],
    }).compileComponents();
    TestBed.inject(ProjectStateService).defaultProject.set('acme');
    TestBed.tick();

    fixture = TestBed.createComponent(ChatHeaderComponent);
  });

  it('renders the title', () => {
    fixture.componentRef.setInput('compact', true);
    fixture.componentRef.setInput('viewTitle', 'Refactoring container runtime');
    fixture.detectChanges();

    const titleEl = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-title"]'
    ) as HTMLElement;
    expect(titleEl).not.toBeNull();
    expect(titleEl.textContent?.trim()).toBe('Refactoring container runtime');
  });

  it('uses default title when none provided', () => {
    fixture.componentRef.setInput('compact', true);
    fixture.detectChanges();
    const titleEl = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-title"]'
    ) as HTMLElement;
    expect(titleEl.textContent?.trim()).toBe('Chat');
  });

  it('renders the project of the active tab', () => {
    fixture.detectChanges();
    const pill = fixture.nativeElement.querySelector('app-chat-header-project');
    expect(pill).not.toBeNull();
  });

  it('shows the history and memory buttons in full (default) mode, with no plus button', () => {
    fixture.detectChanges();
    expect(
      fixture.nativeElement.querySelector('[data-testid="chat-header-history"]')
    ).not.toBeNull();
    expect(
      fixture.nativeElement.querySelector('[data-testid="chat-header-memory"]')
    ).not.toBeNull();
    expect(fixture.nativeElement.querySelector('[data-testid="chat-header-new"]')).toBeNull();
  });

  it('hides conversation controls in compact mode but keeps title + project', () => {
    fixture.componentRef.setInput('compact', true);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="chat-header-history"]')).toBeNull();
    expect(fixture.nativeElement.querySelector('[data-testid="chat-header-memory"]')).toBeNull();
    expect(fixture.nativeElement.querySelector('[data-testid="chat-header-new"]')).toBeNull();
    expect(fixture.nativeElement.querySelector('[data-testid="chat-header-title"]')).not.toBeNull();
    expect(fixture.nativeElement.querySelector('app-chat-header-project')).not.toBeNull();
  });

  it('emits toggleMemory when memory button is clicked', () => {
    fixture.detectChanges();
    let emitted = 0;
    fixture.componentInstance.toggleMemory.subscribe(() => emitted++);

    const btn = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-memory"]'
    ) as HTMLButtonElement;
    btn.click();

    expect(emitted).toBe(1);
  });

  it('emits toggleHistory when hamburger button is clicked', () => {
    fixture.detectChanges();
    let emitted = 0;
    fixture.componentInstance.toggleHistory.subscribe(() => emitted++);

    const btn = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-history"]'
    ) as HTMLButtonElement;
    btn.click();

    expect(emitted).toBe(1);
  });

  it('sets aria-pressed=true on memory button when memoryOpen is true', () => {
    fixture.componentRef.setInput('memoryOpen', true);
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-memory"]'
    ) as HTMLButtonElement;
    expect(btn.getAttribute('aria-pressed')).toBe('true');
  });

  it('sets aria-pressed=false on memory button when memoryOpen is false (default)', () => {
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-memory"]'
    ) as HTMLButtonElement;
    expect(btn.getAttribute('aria-pressed')).toBe('false');
  });

  it('sets aria-pressed=true on history button when historyOpen is true', () => {
    fixture.componentRef.setInput('historyOpen', true);
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-history"]'
    ) as HTMLButtonElement;
    expect(btn.getAttribute('aria-pressed')).toBe('true');
  });

  it('sets aria-pressed=false on history button when historyOpen is false (default)', () => {
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-history"]'
    ) as HTMLButtonElement;
    expect(btn.getAttribute('aria-pressed')).toBe('false');
  });

  it('renders Unicode characters in title verbatim', () => {
    fixture.componentRef.setInput('compact', true);
    fixture.componentRef.setInput('viewTitle', 'Σφαῖρα — тест 漢字');
    fixture.detectChanges();
    const titleEl = fixture.nativeElement.querySelector(
      '[data-testid="chat-header-title"]'
    ) as HTMLElement;
    expect(titleEl.textContent?.trim()).toBe('Σφαῖρα — тест 漢字');
  });

  describe('inline tab strip', () => {
    it('is shown before the project in full mode, with no title', () => {
      fixture.detectChanges();

      const tabs = fixture.nativeElement.querySelector('app-chat-tabs');
      expect(tabs).not.toBeNull();
      expect(fixture.nativeElement.querySelector('[data-testid="chat-header-title"]')).toBeNull();
      const pillContainer = fixture.nativeElement.querySelector('app-chat-header-project')
        ?.parentElement as HTMLElement;
      expect(tabs.nextElementSibling).toBe(pillContainer);
    });

    it('stays hidden in compact mode (no live chat to show tabs for), title stays', () => {
      fixture.componentRef.setInput('compact', true);
      fixture.detectChanges();

      expect(fixture.nativeElement.querySelector('app-chat-tabs')).toBeNull();
      expect(fixture.nativeElement.querySelector('app-chat-header-project')).not.toBeNull();
      expect(
        fixture.nativeElement.querySelector('[data-testid="chat-header-title"]')
      ).not.toBeNull();
    });
  });
});
