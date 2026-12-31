import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Injector, afterNextRender, signal } from '@angular/core';
import { By } from '@angular/platform-browser';
import { CdkTextareaAutosize } from '@angular/cdk/text-field';
import { ComposerComponent } from './composer.component';
import { ComposerAttachments } from './composer-attachments';
import { ChatStateService } from '../../services/chat-state.service';
import { ProjectStateService, type AuthStatusResponse } from '../../services/project-state.service';
import { TauriService } from '../../services/tauri.service';
import { LoggerService } from '../../services/logger.service';
import { FileAttachmentService } from '../../services/file-attachment.service';
import { ImagePreprocessorService } from '../../services/image-preprocessor.service';
import type { StagedAttachment } from '../../models/chat';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { makeMockLogger } from '../../testing/mock-logger';
import { makeChatPair } from '../../testing/chat-pair';
import { makeStagedFile, makeStagedImage } from '../../testing/attachments';
import { makeDragEvent, makePasteEvent } from '../../testing/drag-events';
import { createDeferred } from '../../testing/deferred';
import { SlashService } from '../slash/slash.service';
import { SETTLED_PENDING_CHANGES } from '../../testing/pending-changes';

class ChatStateStub {
  readonly activeTabProject = signal<string | null>(null);
}

class FileAttachmentStub {
  stage = vi.fn(
    async (file: File, _project: string, _signal: AbortSignal): Promise<StagedAttachment<'file'>> =>
      makeStagedFile(file.name, {
        attachment: {
          kind: 'file',
          filename: file.name,
          sizeBytes: file.size,
          containerPath: `/workspace/.speedwave/pastes/${file.name}`,
        },
        sizeBytes: file.size,
      })
  );
  discard = vi.fn();
}

class SlashServiceStub {
  readonly commands = signal<readonly unknown[]>([]);
  readonly discovering = signal(false);
  readonly source = signal<string | null>(null);
  readonly error = signal<string | null>(null);
  readonly unavailable = signal(false);
  readonly isLoadingEmpty = signal(false);
  refresh = vi.fn(async () => undefined);
  filter(_query: string): readonly unknown[] {
    return [];
  }
}

describe('ComposerComponent', () => {
  let fixture: ComponentFixture<ComposerComponent>;
  let component: ComposerComponent;
  let rootEl: HTMLElement;

  beforeEach(async () => {
    await TestBed.configureTestingModule({
      imports: [ComposerComponent],
      providers: [
        { provide: ChatStateService, useClass: ChatStateStub },
        { provide: SlashService, useClass: SlashServiceStub },
        { provide: FileAttachmentService, useClass: FileAttachmentStub },
      ],
    }).compileComponents();

    fixture = TestBed.createComponent(ComposerComponent);
    component = fixture.componentInstance;
    rootEl = fixture.nativeElement as HTMLElement;
    fixture.componentRef.setInput('attachmentDraft', new ComposerAttachments());
    fixture.detectChanges();
  });

  function textarea(): HTMLTextAreaElement {
    const el = rootEl.querySelector<HTMLTextAreaElement>('[data-testid="chat-input"]');
    if (!el) throw new Error('textarea not rendered');
    return el;
  }

  function sendButton(): HTMLButtonElement {
    const el = rootEl.querySelector<HTMLButtonElement>('[data-testid="chat-send"]');
    if (!el) throw new Error('send button not rendered');
    return el;
  }

  function slashButton(): HTMLButtonElement {
    const el = rootEl.querySelector<HTMLButtonElement>('[data-testid="composer-slash"]');
    if (!el) throw new Error('slash button not rendered');
    return el;
  }

  describe('happy path — submit', () => {
    it('emits submitted(value) and resets form when Enter is pressed without Shift', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('hello claude');
      fixture.detectChanges();

      const event = new KeyboardEvent('keydown', { key: 'Enter', shiftKey: false });
      const preventSpy = vi.spyOn(event, 'preventDefault');
      textarea().dispatchEvent(event);

      expect(preventSpy).toHaveBeenCalled();
      expect(emitted).toEqual(['hello claude']);
      expect(component.text.value).toBe('');
    });

    it('emits submitted(value) when send button is clicked', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('ping');
      fixture.detectChanges();

      sendButton().click();

      expect(emitted).toEqual(['ping']);
    });

    it('trims whitespace before emitting', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('  hello  ');
      fixture.detectChanges();

      sendButton().click();

      expect(emitted).toEqual(['hello']);
    });
  });

  describe('dictionary and writing suggestions', () => {
    function assistAttributes(): Record<string, string | null> {
      const ta = textarea();
      return {
        spellcheck: ta.getAttribute('spellcheck'),
        autocorrect: ta.getAttribute('autocorrect'),
        writingsuggestions: ta.getAttribute('writingsuggestions'),
      };
    }

    const ON = { spellcheck: 'true', autocorrect: 'on', writingsuggestions: 'true' };
    const OFF = { spellcheck: 'false', autocorrect: 'off', writingsuggestions: 'false' };

    it('turns them on for an empty field', () => {
      expect(assistAttributes()).toEqual(ON);
    });

    it('turns them on for plain text', () => {
      component.text.setValue('Napisz test');
      fixture.detectChanges();
      expect(assistAttributes()).toEqual(ON);
    });

    it('turns them on when a slash appears mid-sentence', () => {
      component.text.setValue('hello /');
      fixture.detectChanges();
      expect(assistAttributes()).toEqual(ON);
    });

    it('turns them off when the text starts with a slash', () => {
      component.text.setValue('/model sonnet');
      fixture.detectChanges();
      expect(assistAttributes()).toEqual(OFF);
    });

    it('turns them off when the slash follows leading whitespace', () => {
      component.text.setValue('  /model');
      fixture.detectChanges();
      expect(assistAttributes()).toEqual(OFF);
    });

    it('turns them off while the command menu is open', () => {
      component.slashOpen.set(true);
      fixture.detectChanges();
      expect(assistAttributes()).toEqual(OFF);
    });

    it('turns them back on after the slash is removed', () => {
      component.text.setValue('/model');
      fixture.detectChanges();
      expect(assistAttributes()).toEqual(OFF);

      component.text.setValue('model');
      fixture.detectChanges();
      expect(assistAttributes()).toEqual(ON);
    });
  });

  describe('Shift+Enter', () => {
    it('does NOT submit when Shift+Enter is pressed', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('line one');
      fixture.detectChanges();

      const event = new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true });
      const preventSpy = vi.spyOn(event, 'preventDefault');
      textarea().dispatchEvent(event);

      expect(preventSpy).not.toHaveBeenCalled();
      expect(emitted).toEqual([]);
      expect(component.text.value).toBe('line one');
    });
  });

  describe('edge cases', () => {
    it('does not emit when submitting empty text', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('');
      fixture.detectChanges();

      sendButton().click();

      expect(emitted).toEqual([]);
    });

    it('does not emit when submitting whitespace-only text', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('   \n  ');
      fixture.detectChanges();

      sendButton().click();

      expect(emitted).toEqual([]);
    });

    it('handles very long text', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      const longText = 'x'.repeat(10_000);
      component.text.setValue(longText);
      fixture.detectChanges();

      sendButton().click();

      expect(emitted).toEqual([longText]);
    });

    it('does not emit when submitting a lone slash (skill-menu trigger)', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('/');
      fixture.detectChanges();

      sendButton().click();

      expect(emitted).toEqual([]);
    });

    it('does not emit when submitting a slash with surrounding whitespace', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('  /  ');
      fixture.detectChanges();

      sendButton().click();

      expect(emitted).toEqual([]);
    });

    it('emits a real slash command (slash + name)', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('/code-review');
      fixture.detectChanges();

      component.submit();

      expect(emitted).toEqual(['/code-review']);
    });

    it('CAN submit a lone `/` when an image attachment is present (ADR-065)', async () => {
      component.text.setValue('/');
      await component
        .attachmentDraft()
        .add(new File(['x'], 'img.png', { type: 'image/png' }), 'image', async () =>
          makeStagedImage('img.png')
        );
      fixture.detectChanges();
      expect(component.canSubmit()).toBe(true);
    });
  });

  describe('draft held for a resume (SPEED-1045)', () => {
    async function attachImage(): Promise<void> {
      await component
        .attachmentDraft()
        .add(new File(['x'], 'img.png', { type: 'image/png' }), 'image', async () =>
          makeStagedImage('img.png')
        );
    }

    it('keeps the text and attachments after a submit when the send only resumes the session', async () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      fixture.componentRef.setInput('holdsDraftOnSend', (n: number) => n > 0);
      component.text.setValue('with a picture');
      await attachImage();
      fixture.detectChanges();

      component.submit();

      expect(emitted).toEqual(['with a picture']);
      expect(component.text.value).toBe('with a picture');
      expect(component.attachmentDraft().records()).toHaveLength(1);
    });

    it('keeps the draft when the predicate flips to false during the emit', async () => {
      let holds = true;
      fixture.componentRef.setInput('holdsDraftOnSend', (n: number) => holds && n > 0);
      component.submitted.subscribe(() => {
        holds = false;
      });
      component.text.setValue('with a picture');
      await attachImage();
      fixture.detectChanges();

      component.submit();

      expect(component.text.value).toBe('with a picture');
      expect(component.attachmentDraft().records()).toHaveLength(1);
    });

    it('clears a text-only draft after a submit that resumes the session', () => {
      fixture.componentRef.setInput('holdsDraftOnSend', (n: number) => n > 0);
      component.text.setValue('only text');
      fixture.detectChanges();

      component.submit();

      expect(component.text.value).toBe('');
    });
  });

  describe('disabled state', () => {
    it('prevents submission via Enter when disabled', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      fixture.componentRef.setInput('disabled', true);
      component.text.setValue('blocked');
      fixture.detectChanges();

      const event = new KeyboardEvent('keydown', { key: 'Enter', shiftKey: false });
      textarea().dispatchEvent(event);

      expect(emitted).toEqual([]);
      expect(component.text.value).toBe('blocked');
    });

    it('send button is disabled when text is empty', () => {
      component.text.setValue('');
      fixture.detectChanges();
      expect(sendButton().hasAttribute('disabled')).toBe(true);
    });

    it('send button is disabled when disabled input is true', () => {
      fixture.componentRef.setInput('disabled', true);
      component.text.setValue('ready');
      fixture.detectChanges();
      expect(sendButton().hasAttribute('disabled')).toBe(true);
    });

    it('send button is enabled when text is present and not disabled', () => {
      component.text.setValue('ready');
      fixture.detectChanges();
      expect(sendButton().hasAttribute('disabled')).toBe(false);
    });

    it('textarea disabled attribute reflects disabled input', () => {
      fixture.componentRef.setInput('disabled', true);
      fixture.detectChanges();
      expect(textarea().hasAttribute('disabled')).toBe(true);

      fixture.componentRef.setInput('disabled', false);
      fixture.detectChanges();
      expect(textarea().hasAttribute('disabled')).toBe(false);
    });
  });

  describe('send blocked while a session starts', () => {
    function enter(): void {
      textarea().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: false }));
    }

    function routes(): { submitted: string[]; queued: string[] } {
      const out = { submitted: [] as string[], queued: [] as string[] };
      component.submitted.subscribe((v) => out.submitted.push(v.payload));
      component.queueRequested.subscribe((v) => out.queued.push(v));
      return out;
    }

    async function attachImage(): Promise<void> {
      await component
        .attachmentDraft()
        .add(new File(['x'], 'img.png', { type: 'image/png' }), 'image', async () =>
          makeStagedImage('img.png')
        );
    }

    it('queues the text on Enter and clears the field', () => {
      const out = routes();
      fixture.componentRef.setInput('sendBlocked', () => true);
      component.text.setValue('wait for the session');
      fixture.detectChanges();

      enter();

      expect(out).toEqual({ submitted: [], queued: ['wait for the session'] });
      expect(component.text.value).toBe('');
    });

    it('queues a submit when a start began after the last render', () => {
      const out = routes();
      const blocked = signal(false);
      fixture.componentRef.setInput('sendBlocked', blocked);
      component.text.setValue('typed before the start');
      fixture.detectChanges();

      blocked.set(true);
      enter();

      expect(out).toEqual({ submitted: [], queued: ['typed before the start'] });
    });

    it('queues the plan-mode payload', () => {
      const out = routes();
      fixture.componentRef.setInput('sendBlocked', () => true);
      component.setPlanMode(true);
      component.text.setValue('plan it');
      fixture.detectChanges();

      enter();

      expect(out.queued).toHaveLength(1);
      expect(out.queued[0].startsWith('[Plan mode]')).toBe(true);
      expect(out.queued[0].endsWith('plan it')).toBe(true);
    });

    it('keeps the send button enabled for text and the field editable', () => {
      fixture.componentRef.setInput('sendBlocked', () => true);
      component.text.setValue('ready');
      fixture.detectChanges();

      expect(component.canSubmit()).toBe(true);
      expect(sendButton().hasAttribute('disabled')).toBe(false);
      expect(textarea().hasAttribute('disabled')).toBe(false);
    });

    it('disables the send for blank text', () => {
      fixture.componentRef.setInput('sendBlocked', () => true);
      component.text.setValue('   ');
      fixture.detectChanges();

      expect(component.canSubmit()).toBe(false);
      expect(sendButton().hasAttribute('disabled')).toBe(true);
    });

    it('refuses a submit with an attachment and keeps the draft (ADR-065)', async () => {
      const out = routes();
      fixture.componentRef.setInput('sendBlocked', () => true);
      component.text.setValue('with a picture');
      await attachImage();
      fixture.detectChanges();

      expect(component.canSubmit()).toBe(false);
      enter();

      expect(out).toEqual({ submitted: [], queued: [] });
      expect(component.text.value).toBe('with a picture');
      expect(component.attachmentDraft().records()).toHaveLength(1);
    });

    it('tells the user the session is starting and that Enter queues, ahead of the streaming hint', () => {
      const blocked = signal(true);
      fixture.componentRef.setInput('sendBlocked', blocked);
      fixture.detectChanges();
      expect(textarea().getAttribute('placeholder')).toBe(
        'starting session... Enter queues your message'
      );

      fixture.componentRef.setInput('streaming', true);
      fixture.detectChanges();
      expect(textarea().getAttribute('placeholder')).toBe(
        'starting session... Enter queues your message'
      );

      blocked.set(false);
      fixture.detectChanges();
      expect(textarea().getAttribute('placeholder')).toBe('queue next message...');
    });

    it('sends when the block lifted after the last render', () => {
      const out = routes();
      const blocked = signal(true);
      fixture.componentRef.setInput('sendBlocked', blocked);
      component.text.setValue('the start just ended');
      fixture.detectChanges();

      blocked.set(false);
      enter();

      expect(out).toEqual({ submitted: ['the start just ended'], queued: [] });
    });
  });

  describe('text returned from a failed session start', () => {
    function handled(): { count: number } {
      const out = { count: 0 };
      component.returnedTextHandled.subscribe(() => out.count++);
      return out;
    }

    it('puts the text into an empty field', () => {
      const out = handled();
      fixture.componentRef.setInput('returnedText', 'my early message');
      fixture.detectChanges();

      expect(component.text.value).toBe('my early message');
      expect(component.planMode()).toBe(false);
      expect(out.count).toBe(1);
    });

    it('restores plan mode and strips its prefix from a plan-mode payload', () => {
      const payload = planPayload('plan it');
      const out = handled();

      fixture.componentRef.setInput('returnedText', payload);
      fixture.detectChanges();

      expect(component.text.value).toBe('plan it');
      expect(component.planMode()).toBe(true);
      expect(out.count).toBe(1);
    });

    it('puts the returned text before text the user typed meanwhile, after a blank line', () => {
      const out = handled();
      component.text.setValue('something newer');
      fixture.detectChanges();

      fixture.componentRef.setInput('returnedText', 'my early message');
      fixture.detectChanges();

      expect(component.text.value).toBe('my early message\n\nsomething newer');
      expect(component.planMode()).toBe(false);
      expect(out.count).toBe(1);
    });

    it('turns plan mode on when a plan-mode payload comes back into a typed field', () => {
      const payload = planPayload('plan it');
      const out = handled();
      component.text.setValue('something newer');
      fixture.detectChanges();

      fixture.componentRef.setInput('returnedText', payload);
      fixture.detectChanges();

      expect(component.text.value).toBe('plan it\n\nsomething newer');
      expect(component.planMode()).toBe(true);
      expect(out.count).toBe(1);
    });

    it('takes the text back after the render, so a draft restored in that render keeps it', () => {
      const out = handled();
      fixture.componentRef.setInput('returnedText', 'my early message');
      afterNextRender(() => component.setText('restored draft'), {
        injector: TestBed.inject(Injector),
      });
      fixture.detectChanges();

      expect(component.text.value).toBe('my early message\n\nrestored draft');
      expect(out.count).toBe(1);
    });

    it('treats a whitespace-only field as empty', () => {
      const out = handled();
      component.text.setValue('  \n ');
      fixture.detectChanges();

      fixture.componentRef.setInput('returnedText', 'my early message');
      fixture.detectChanges();

      expect(component.text.value).toBe('my early message');
      expect(out.count).toBe(1);
    });

    it('does nothing for an empty returned text', () => {
      const out = handled();
      component.text.setValue('typed');
      fixture.componentRef.setInput('returnedText', '');
      fixture.detectChanges();

      expect(component.text.value).toBe('typed');
      expect(out.count).toBe(0);
    });

    function planPayload(text: string): string {
      let payload = '';
      component.queueRequested.subscribe((v) => (payload = v));
      component.setPlanMode(true);
      fixture.componentRef.setInput('sendBlocked', () => true);
      component.text.setValue(text);
      component.submit();
      fixture.componentRef.setInput('sendBlocked', () => false);
      component.setPlanMode(false);
      return payload;
    }
  });

  describe('slash menu trigger', () => {
    function dispatchInputAt(value: string, caretPos: number): void {
      const ta = textarea();
      component.text.setValue(value);
      ta.value = value;
      ta.setSelectionRange(caretPos, caretPos);
      ta.dispatchEvent(new Event('input'));
      fixture.detectChanges();
    }

    it('opens the slash popover when typing `/` at position 0', () => {
      const events: boolean[] = [];
      component.slashOpenChange.subscribe((e) => events.push(e));
      dispatchInputAt('/', 1);
      expect(component.slashOpen()).toBe(true);
      expect(events).toEqual([true]);
    });

    it('opens the slash popover when typing `/` after leading whitespace', () => {
      dispatchInputAt('  /', 3);
      expect(component.slashOpen()).toBe(true);
    });

    it('does NOT open the slash popover when `/` appears mid-sentence', () => {
      dispatchInputAt('hello /', 7);
      expect(component.slashOpen()).toBe(false);
    });

    it('updates the slash query when the user types after `/`', () => {
      dispatchInputAt('/rev', 4);
      expect(component.slashOpen()).toBe(true);
      expect(component.slashQuery()).toBe('rev');
    });

    it('runs discovery on open when no commands are cached', () => {
      const chatState = TestBed.inject(ChatStateService) as unknown as ChatStateStub;
      const slash = TestBed.inject(SlashService) as unknown as SlashServiceStub;
      chatState.activeTabProject.set('acme');
      slash.commands.set([]);
      slash.source.set('Unavailable');
      dispatchInputAt('/', 1);
      expect(slash.refresh).toHaveBeenCalledWith('acme');
    });

    it('does not re-run discovery on open while commands are cached', () => {
      const chatState = TestBed.inject(ChatStateService) as unknown as ChatStateStub;
      const slash = TestBed.inject(SlashService) as unknown as SlashServiceStub;
      chatState.activeTabProject.set('acme');
      slash.commands.set([{ name: 'speedwave-tdd' }]);
      slash.source.set('Init');
      dispatchInputAt('/', 1);
      expect(slash.refresh).not.toHaveBeenCalled();
    });

    it('opens the slash popover when the slash toolbar button is clicked and inserts `/`', async () => {
      const events: boolean[] = [];
      component.slashOpenChange.subscribe((e) => events.push(e));
      slashButton().click();
      await Promise.resolve();
      fixture.detectChanges();
      expect(component.text.value).toBe('/');
      expect(component.slashOpen()).toBe(true);
      expect(events).toContain(true);
    });

    it('slash button click does nothing when disabled', () => {
      const events: boolean[] = [];
      component.slashOpenChange.subscribe((e) => events.push(e));
      fixture.componentRef.setInput('disabled', true);
      fixture.detectChanges();
      slashButton().click();
      expect(component.slashOpen()).toBe(false);
      expect(events).toEqual([]);
    });
  });

  describe('ARIA', () => {
    it('textarea has aria-label "Compose message"', () => {
      expect(textarea().getAttribute('aria-label')).toBe('Compose message');
    });

    it('send button has aria-label "Send"', () => {
      expect(sendButton().getAttribute('aria-label')).toBe('Send');
    });
  });

  describe('placeholder', () => {
    it('uses default placeholder when none provided', () => {
      expect(textarea().getAttribute('placeholder')).toBe('message speedwave...');
    });

    it('honors custom placeholder input', () => {
      fixture.componentRef.setInput('placeholder', 'say something');
      fixture.detectChanges();
      expect(textarea().getAttribute('placeholder')).toBe('say something');
    });

    it('swaps to "queue next message..." when streaming', () => {
      fixture.componentRef.setInput('streaming', true);
      fixture.detectChanges();
      expect(textarea().getAttribute('placeholder')).toBe('queue next message...');
    });
  });

  describe('queued message (ADR-045)', () => {
    function queuedRow(): HTMLElement | null {
      return rootEl.querySelector<HTMLElement>('[data-testid="composer-queued"]');
    }

    function queuedText(): HTMLElement | null {
      return rootEl.querySelector<HTMLElement>('[data-testid="composer-queued-text"]');
    }

    function queuedCancel(): HTMLButtonElement | null {
      return rootEl.querySelector<HTMLButtonElement>('[data-testid="composer-queued-cancel"]');
    }

    it('does not render queued row when queuedText is empty', () => {
      expect(queuedRow()).toBeNull();
    });

    it('renders queued preview with truncation past 80 chars', () => {
      const long = 'a'.repeat(120);
      fixture.componentRef.setInput('queuedText', long);
      fixture.detectChanges();
      expect(queuedRow()).not.toBeNull();
      const txt = queuedText()?.textContent ?? '';
      expect(txt.length).toBeLessThanOrEqual(80);
      expect(txt.endsWith('…')).toBe(true);
    });

    it('renders short queued text verbatim', () => {
      fixture.componentRef.setInput('queuedText', 'pick up where we left off');
      fixture.detectChanges();
      expect(queuedText()?.textContent?.trim()).toBe('pick up where we left off');
    });

    it('cancel button has aria-label "Cancel queued message"', () => {
      fixture.componentRef.setInput('queuedText', 'next');
      fixture.detectChanges();
      expect(queuedCancel()?.getAttribute('aria-label')).toBe('Cancel queued message');
    });

    it('clicking cancel emits queueCancelled', () => {
      fixture.componentRef.setInput('queuedText', 'next');
      fixture.detectChanges();
      const events: number[] = [];
      component.queueCancelled.subscribe(() => events.push(1));
      queuedCancel()!.click();
      expect(events).toEqual([1]);
    });

    it('emits queueRequested(text) instead of submitted when streaming', () => {
      fixture.componentRef.setInput('streaming', true);
      fixture.detectChanges();
      const submitted: string[] = [];
      const queued: string[] = [];
      component.submitted.subscribe((v) => submitted.push(v.payload));
      component.queueRequested.subscribe((v) => queued.push(v));
      component.text.setValue('next turn');
      fixture.detectChanges();
      component.submit();
      expect(submitted).toEqual([]);
      expect(queued).toEqual(['next turn']);
      expect(component.text.value).toBe('');
    });

    it('emits submitted (not queueRequested) when not streaming', () => {
      const submitted: string[] = [];
      const queued: string[] = [];
      component.submitted.subscribe((v) => submitted.push(v.payload));
      component.queueRequested.subscribe((v) => queued.push(v));
      component.text.setValue('regular send');
      fixture.detectChanges();
      sendButton().click();
      expect(submitted).toEqual(['regular send']);
      expect(queued).toEqual([]);
    });

    it('disabled input still blocks both routes', () => {
      fixture.componentRef.setInput('disabled', true);
      fixture.componentRef.setInput('streaming', true);
      fixture.detectChanges();
      const submitted: string[] = [];
      const queued: string[] = [];
      component.submitted.subscribe((v) => submitted.push(v.payload));
      component.queueRequested.subscribe((v) => queued.push(v));
      component.text.enable({ emitEvent: false });
      component.text.setValue('blocked');
      component.text.disable({ emitEvent: false });
      fixture.detectChanges();
      expect(component.canSubmit()).toBe(false);
      component.submit();
      expect(submitted).toEqual([]);
      expect(queued).toEqual([]);
    });
  });

  describe('plan mode toggle', () => {
    it('starts in act mode (planMode is false)', () => {
      expect(component.planMode()).toBe(false);
    });

    it('togglePlanMode flips the signal', () => {
      component.togglePlanMode();
      expect(component.planMode()).toBe(true);
      component.togglePlanMode();
      expect(component.planMode()).toBe(false);
    });

    it('setPlanMode sets an explicit value (tab restore)', () => {
      component.setPlanMode(true);
      expect(component.planMode()).toBe(true);
      component.setPlanMode(false);
      expect(component.planMode()).toBe(false);
    });

    it('emits the raw text in act mode', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.text.setValue('refactor this');
      fixture.detectChanges();
      component.submit();
      expect(emitted).toEqual(['refactor this']);
    });

    it('prefixes the message with the plan-mode directive when active', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.togglePlanMode();
      component.text.setValue('refactor this');
      fixture.detectChanges();
      component.submit();
      expect(emitted).toHaveLength(1);
      expect(emitted[0]).toContain('Plan mode');
      expect(emitted[0]).toContain('refactor this');
      expect(emitted[0].endsWith('refactor this')).toBe(true);
    });

    it('plan mode survives across submissions until toggled off', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      component.togglePlanMode();
      component.text.setValue('first');
      fixture.detectChanges();
      component.submit();
      component.text.setValue('second');
      fixture.detectChanges();
      component.submit();
      expect(emitted[0]).toContain('Plan mode');
      expect(emitted[1]).toContain('Plan mode');
      expect(emitted[0]).toContain('first');
      expect(emitted[1]).toContain('second');
    });
  });

  describe('model selector', () => {
    it('renders app-model-selector instead of the old read-only model span', () => {
      const selector = fixture.debugElement.query(By.css('app-model-selector'));
      expect(selector).toBeTruthy();
    });

    it('forwards sessionAwaited() to the model selector', () => {
      const selector = fixture.debugElement.query(By.css('app-model-selector'));
      expect(selector.componentInstance.sessionAwaited()).toBe(false);

      fixture.componentRef.setInput('sessionAwaited', true);
      fixture.detectChanges();

      expect(selector.componentInstance.sessionAwaited()).toBe(true);
    });

    it('forwards the tab and its pair to the model selector and the harness to the harness selector', () => {
      const pair = makeChatPair('local', { harness: 'claude-code', model: 'qwen' });
      fixture.componentRef.setInput('tabId', 'tab-1');
      fixture.componentRef.setInput('pair', pair);
      fixture.detectChanges();

      const selector = fixture.debugElement.query(By.css('app-model-selector'));
      expect(selector.componentInstance.tabId()).toBe('tab-1');
      expect(selector.componentInstance.pair()).toEqual(pair);
      const harness = fixture.debugElement.query(By.css('app-harness-selector'));
      expect(harness.componentInstance.harness()).toBe('claude-code');
    });

    it('forwards streaming() to the model selector', () => {
      fixture.componentRef.setInput('streaming', true);
      fixture.detectChanges();
      const selector = fixture.debugElement.query(By.css('app-model-selector'));
      expect(selector.componentInstance.streaming()).toBe(true);
    });

    it('re-emits the model selector modelSelected event unchanged for the parent to handle', () => {
      const selector = fixture.debugElement.query(By.css('app-model-selector'));
      const emissions: unknown[] = [];
      fixture.componentInstance.modelSelected.subscribe((sel) => emissions.push(sel));

      selector.triggerEventHandler('modelSelected', {
        catalogId: 'claude-sonnet-5',
        wireId: 'claude-sonnet-5',
        providerId: 'anthropic',
        kind: 'anthropic_oauth',
      });

      expect(emissions).toEqual([
        {
          catalogId: 'claude-sonnet-5',
          wireId: 'claude-sonnet-5',
          providerId: 'anthropic',
          kind: 'anthropic_oauth',
        },
      ]);
    });
  });

  describe('overlayWidth', () => {
    it('reflects the textarea width read at call time, not a cached first read', () => {
      const el = textarea();
      Object.defineProperty(el, 'offsetWidth', { value: 300, configurable: true });
      expect(component.overlayWidth()).toBe('300px');

      Object.defineProperty(el, 'offsetWidth', { value: 500, configurable: true });
      expect(component.overlayWidth()).toBe('500px');
    });
  });

  describe('contextLabel', () => {
    it('does not render the context span when contextLabel is empty (default)', () => {
      const span = rootEl.querySelector('[data-testid="composer-context"]');
      expect(span).toBeNull();
    });

    it('renders the bound contextLabel text', () => {
      fixture.componentRef.setInput('contextLabel', '200k');
      fixture.detectChanges();
      const span = rootEl.querySelector('[data-testid="composer-context"]');
      expect(span?.textContent?.trim()).toBe('200k');
    });
  });

  describe('manual resize', () => {
    function autosize(): CdkTextareaAutosize {
      return fixture.debugElement
        .query(By.directive(CdkTextareaAutosize))
        .injector.get(CdkTextareaAutosize);
    }

    function handle(): HTMLElement {
      const el = rootEl.querySelector<HTMLElement>('[data-testid="composer-resize-handle"]');
      if (!el) throw new Error('resize handle not rendered');
      return el;
    }

    it('renders a resize handle', () => {
      expect(rootEl.querySelector('[data-testid="composer-resize-handle"]')).not.toBeNull();
    });

    it('disables autosize and applies a taller height when dragged up', () => {
      component.onResizeStart();
      expect(autosize().enabled).toBe(false);
      component.onResizeBy(300);
      const target = Math.min(Math.round(window.innerHeight * 0.6), Math.max(56, 300));
      expect(textarea().style.height).toBe(`${target}px`);
    });

    it('clamps to the 56px floor for small or negative deltas', () => {
      component.onResizeStart();
      component.onResizeBy(-500);
      expect(textarea().style.height).toBe('56px');
    });

    it('clamps to the viewport-derived ceiling for large deltas', () => {
      component.onResizeStart();
      component.onResizeBy(100000);
      const ceiling = Math.round(window.innerHeight * 0.6);
      expect(textarea().style.height).toBe(`${ceiling}px`);
    });

    it('lifts the CDK row cap so the drag can exceed 8 rows', () => {
      component.onResizeStart();
      expect(textarea().style.maxHeight).toBe('none');
      component.onResizeBy(100000);
      const ceiling = Math.round(window.innerHeight * 0.6);
      expect(textarea().style.height).toBe(`${ceiling}px`);
    });

    it('reset re-enables autosize, clears inline height and restores the row cap', () => {
      component.onResizeStart();
      component.onResizeBy(300);
      expect(autosize().enabled).toBe(false);
      expect(textarea().style.maxHeight).toBe('none');
      component.onResizeReset();
      expect(autosize().enabled).toBe(true);
      expect(textarea().style.height).toBe('');
      expect(textarea().style.maxHeight).toBe('');
    });

    it('submitting a message restores autosize (does not stay stuck tall)', () => {
      component.text.setValue('a long message');
      fixture.detectChanges();
      component.onResizeStart();
      component.onResizeBy(300);
      expect(autosize().enabled).toBe(false);
      component.submit();
      expect(autosize().enabled).toBe(true);
      expect(textarea().style.height).toBe('');
      expect(textarea().style.maxHeight).toBe('');
    });

    it('focusInput (new conversation) restores autosize', () => {
      component.onResizeStart();
      component.onResizeBy(300);
      expect(autosize().enabled).toBe(false);
      component.focusInput();
      expect(autosize().enabled).toBe(true);
      expect(textarea().style.maxHeight).toBe('');
    });

    it('tracks aria value: base on start, target on drag, null after reset', () => {
      component.onResizeStart();
      expect(component.resizeValueNow()).toBe(0);
      component.onResizeBy(300);
      const target = Math.min(Math.round(window.innerHeight * 0.6), Math.max(56, 300));
      expect(component.resizeValueNow()).toBe(target);
      expect(component.resizeValueMax()).toBe(Math.round(window.innerHeight * 0.6));
      component.onResizeReset();
      expect(component.resizeValueNow()).toBeNull();
      expect(component.resizeValueMax()).toBe(0);
    });

    it('renders the full aria value set only while resizing', () => {
      expect(handle().hasAttribute('aria-valuenow')).toBe(false);
      expect(handle().hasAttribute('aria-valuemin')).toBe(false);
      expect(handle().hasAttribute('aria-valuemax')).toBe(false);
      component.onResizeStart();
      component.onResizeBy(300);
      fixture.detectChanges();
      expect(handle().getAttribute('aria-valuemin')).toBe('56');
      expect(handle().hasAttribute('aria-valuenow')).toBe(true);
      expect(handle().hasAttribute('aria-valuemax')).toBe(true);
      component.onResizeReset();
      fixture.detectChanges();
      expect(handle().hasAttribute('aria-valuemin')).toBe(false);
      expect(handle().hasAttribute('aria-valuemax')).toBe(false);
    });

    it('onResizeEnd is a no-op (no throw) when the slash menu is closed', () => {
      component.onResizeStart();
      expect(() => component.onResizeEnd()).not.toThrow();
    });

    it('ArrowUp on the handle grows the textarea and disables autosize', () => {
      handle().dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true }));
      expect(autosize().enabled).toBe(false);
      expect(textarea().style.height).toBe('56px');
    });

    it('dragging the handle up applies the pointer delta as height', () => {
      const h = handle();
      h.dispatchEvent(new PointerEvent('pointerdown', { clientY: 200, button: 0, pointerId: 1 }));
      h.dispatchEvent(new PointerEvent('pointermove', { clientY: 100, pointerId: 1 }));
      expect(textarea().style.height).toBe('100px');
      h.dispatchEvent(new PointerEvent('pointerup', { clientY: 100, pointerId: 1 }));
    });

    it('does not resize via the handle while disabled', () => {
      fixture.componentRef.setInput('disabled', true);
      fixture.detectChanges();
      handle().dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true }));
      expect(textarea().style.height).toBe('');
    });
  });

  describe('staged transcript', () => {
    function transcriptRow(): HTMLElement | null {
      return rootEl.querySelector<HTMLElement>('[data-testid="composer-transcript"]');
    }

    function detachButton(): HTMLButtonElement | null {
      return rootEl.querySelector<HTMLButtonElement>('[data-testid="composer-transcript-detach"]');
    }

    it('renders no transcript row by default', () => {
      expect(transcriptRow()).toBeNull();
    });

    it('names the attached recording and the destination, so the user knows the text leaves the machine', () => {
      fixture.componentRef.setInput('transcriptName', 'Sprint review');
      fixture.detectChanges();
      expect(transcriptRow()?.textContent).toContain('Transcript:');
      expect(
        rootEl.querySelector('[data-testid="composer-transcript-name"]')?.textContent?.trim()
      ).toBe('Sprint review');
      expect(transcriptRow()?.textContent).toContain('next message');
      expect(transcriptRow()?.textContent).toContain('LLM provider');
    });

    it('emits transcriptDetached when the row is unpinned', () => {
      const detached: number[] = [];
      component.transcriptDetached.subscribe(() => detached.push(1));
      fixture.componentRef.setInput('transcriptName', 'Sprint review');
      fixture.detectChanges();
      expect(detachButton()?.getAttribute('aria-label')).toBe('Detach meeting transcript');
      detachButton()!.click();
      expect(detached.length).toBe(1);
    });

    it('loads a draft into the field and reports it applied', async () => {
      const applied: number[] = [];
      component.draftApplied.subscribe(() => applied.push(1));
      fixture.componentRef.setInput('draftText', 'summarize the meeting');
      fixture.detectChanges();
      await fixture.whenStable();
      expect(component.text.value).toBe('summarize the meeting');
      expect(applied.length).toBe(1);
      expect(textarea().selectionStart).toBe('summarize the meeting'.length);
    });

    it('leaves user edits alone once the parent clears the draft', async () => {
      fixture.componentRef.setInput('draftText', 'summarize the meeting');
      fixture.detectChanges();
      component.text.setValue('my own prompt');
      fixture.componentRef.setInput('draftText', '');
      fixture.detectChanges();
      await fixture.whenStable();
      expect(component.text.value).toBe('my own prompt');
    });

    it('does not submit an empty field, so a cleared prompt sends nothing', () => {
      const emitted: string[] = [];
      component.submitted.subscribe((v) => emitted.push(v.payload));
      fixture.componentRef.setInput('transcriptName', 'Sprint review');
      component.text.setValue('');
      fixture.detectChanges();
      textarea().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: false }));
      expect(emitted).toEqual([]);
      expect(transcriptRow()).not.toBeNull();
    });
  });

  describe('attachment error', () => {
    function attachmentErrorEl(): HTMLElement | null {
      return rootEl.querySelector<HTMLElement>('[data-testid="composer-attachment-error"]');
    }

    it('shows an English error when an image is dropped with no active project', () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      const file = new File(['x'], 'a.png', { type: 'image/png' });

      dropTarget.dispatchEvent(makeDragEvent('drop', [file]));
      fixture.detectChanges();

      expect(attachmentErrorEl()?.textContent?.trim()).toBe(
        'Select a project before attaching a file.'
      );
    });

    it('shows the same error when a non-image file is dropped with no active project', () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      const file = new File(['x'], 'notes.pdf', { type: 'application/pdf' });

      dropTarget.dispatchEvent(makeDragEvent('drop', [file]));
      fixture.detectChanges();

      expect(attachmentErrorEl()?.textContent?.trim()).toBe(
        'Select a project before attaching a file.'
      );
    });

    it('names dropped folders instead of attaching them', () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;

      dropTarget.dispatchEvent(makeDragEvent('drop', [{ directory: 'docs' }]));
      fixture.detectChanges();

      expect(attachmentErrorEl()?.textContent?.trim()).toBe('Folders cannot be attached: docs');
    });

    it('a new drop replaces the errors of the previous one', () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      dropTarget.dispatchEvent(makeDragEvent('drop', [{ directory: 'old' }]));

      dropTarget.dispatchEvent(makeDragEvent('drop', [{ directory: 'new' }]));
      fixture.detectChanges();

      expect(attachmentErrorEl()?.textContent?.trim()).toBe('Folders cannot be attached: new');
    });
  });

  describe('non-image attachments (SPEED-801)', () => {
    let uploads: FileAttachmentStub;

    function flush(): Promise<void> {
      return new Promise((resolve) => setTimeout(resolve, 0));
    }

    beforeEach(() => {
      (TestBed.inject(ChatStateService) as unknown as ChatStateStub).activeTabProject.set('acme');
      uploads = TestBed.inject(FileAttachmentService) as unknown as FileAttachmentStub;
    });

    function errorText(): string | undefined {
      return rootEl.querySelector('[data-testid="composer-attachment-error"]')?.textContent?.trim();
    }

    it('stages a dropped PDF through the upload service and renders a file pill', async () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      const file = new File(['%PDF-1.7'], 'notes.pdf', { type: 'application/pdf' });

      dropTarget.dispatchEvent(makeDragEvent('drop', [file]));
      await flush();
      fixture.detectChanges();

      expect(uploads.stage).toHaveBeenCalledWith(file, 'acme', expect.any(AbortSignal));
      const pill = rootEl.querySelector('[data-testid="composer-attachment-file"]');
      expect(pill?.textContent).toContain('notes.pdf');
      expect(rootEl.querySelector('[data-testid="composer-attachment-error"]')).toBeNull();
      expect(component.attachmentDraft().ready()).toEqual([
        {
          kind: 'file',
          filename: 'notes.pdf',
          sizeBytes: 8,
          containerPath: '/workspace/.speedwave/pastes/notes.pdf',
        },
      ]);
    });

    it('stages a file without a MIME type too', async () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      const file = new File(['x'], 'Makefile', { type: '' });

      dropTarget.dispatchEvent(makeDragEvent('drop', [file]));
      await flush();

      expect(uploads.stage).toHaveBeenCalledWith(file, 'acme', expect.any(AbortSignal));
    });

    it('keeps the folder notice of a drop that also carried a file', async () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      const file = new File(['x'], 'notes.pdf', { type: 'application/pdf' });

      dropTarget.dispatchEvent(makeDragEvent('drop', [file, { directory: 'docs' }]));
      await flush();
      fixture.detectChanges();

      expect(rootEl.querySelector('[data-testid="composer-attachment-file"]')).not.toBeNull();
      expect(errorText()).toBe('Folders cannot be attached: docs');
    });

    it('captures a pasted non-image file and suppresses the default text paste', async () => {
      const file = new File(['a,b\n1,2'], 'data.csv', { type: 'text/csv' });
      const ev = makePasteEvent([file]);
      const preventSpy = vi.spyOn(ev, 'preventDefault');

      textarea().dispatchEvent(ev);
      await flush();

      expect(preventSpy).toHaveBeenCalled();
      expect(uploads.stage).toHaveBeenCalledWith(file, 'acme', expect.any(AbortSignal));
    });

    it('reports a pasted folder instead of attaching it', () => {
      const ev = makePasteEvent([{ directory: 'docs' }]);
      const preventSpy = vi.spyOn(ev, 'preventDefault');

      textarea().dispatchEvent(ev);
      fixture.detectChanges();

      expect(preventSpy).toHaveBeenCalled();
      expect(uploads.stage).not.toHaveBeenCalled();
      expect(errorText()).toBe('Folders cannot be attached: docs');
    });

    it('leaves a paste without file items to the browser', () => {
      const ev = makePasteEvent([{ text: 'plain text' }]);
      const preventSpy = vi.spyOn(ev, 'preventDefault');

      textarea().dispatchEvent(ev);

      expect(preventSpy).not.toHaveBeenCalled();
      expect(uploads.stage).not.toHaveBeenCalled();
    });

    it('shows the text an upload command rejected with and keeps the strip empty', async () => {
      uploads.stage.mockRejectedValueOnce('failed to write x.part: No space left on device');
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;

      dropTarget.dispatchEvent(makeDragEvent('drop', [new File(['x'], 'big.iso', { type: '' })]));
      await flush();
      fixture.detectChanges();

      expect(errorText()).toBe('big.iso: failed to write x.part: No space left on device');
      expect(rootEl.querySelector('[data-testid="composer-attachment-strip"]')).toBeNull();
    });

    it('names every file of a drop that failed, not only the last one', async () => {
      uploads.stage.mockRejectedValueOnce('disk full').mockRejectedValueOnce('disk still full');
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;

      dropTarget.dispatchEvent(
        makeDragEvent('drop', [
          new File(['a'], 'a.bin', { type: '' }),
          new File(['b'], 'b.bin', { type: '' }),
          new File(['c'], 'c.bin', { type: '' }),
        ])
      );
      await flush();
      fixture.detectChanges();

      expect(component.attachmentDraft().error()).toBe('a.bin: disk full\nb.bin: disk still full');
      expect(
        component
          .attachmentDraft()
          .records()
          .map((r) => r.filename)
      ).toEqual(['c.bin']);
    });

    it('refuses Enter and the send button while a file is still uploading, and keeps the upload going', async () => {
      const emitted: unknown[] = [];
      component.submitted.subscribe((v) => emitted.push(v));
      const pending = createDeferred<StagedAttachment<'file'>>();
      let seen: AbortSignal | undefined;
      uploads.stage.mockImplementationOnce((_file, _project, signal) => {
        seen = signal;
        return pending.promise;
      });
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      dropTarget.dispatchEvent(makeDragEvent('drop', [new File(['x'], 'big.iso', { type: '' })]));
      component.text.setValue('read this');
      fixture.detectChanges();

      textarea().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', cancelable: true }));
      sendButton().click();

      expect(emitted).toEqual([]);
      expect(sendButton().disabled).toBe(true);
      expect(component.attachmentDraft().records()).toHaveLength(1);
      expect(seen?.aborted).toBe(false);
      pending.resolve(makeStagedFile('big.iso'));
      await flush();
    });

    it('stops a drop once its tab is closed and stages none of the remaining files', async () => {
      const first = createDeferred<StagedAttachment<'file'>>();
      uploads.stage.mockImplementationOnce(() => first.promise);
      const draft = component.attachmentDraft();
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      dropTarget.dispatchEvent(
        makeDragEvent('drop', [
          new File(['a'], 'a.bin', { type: '' }),
          new File(['b'], 'b.bin', { type: '' }),
        ])
      );

      draft.dispose();
      const staged = makeStagedFile('a.bin');
      first.resolve(staged);
      await flush();

      expect(uploads.stage).toHaveBeenCalledTimes(1);
      expect(staged.discard).toHaveBeenCalledOnce();
      expect(draft.records()).toHaveLength(0);
    });

    it('submits the staged file with the message and clears the strip', async () => {
      const emitted: { attachments: { kind: string }[] }[] = [];
      component.submitted.subscribe((v) => emitted.push(v));
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      dropTarget.dispatchEvent(
        makeDragEvent('drop', [new File(['x'], 'notes.pdf', { type: 'application/pdf' })])
      );
      await flush();
      component.text.setValue('read this');
      fixture.detectChanges();

      component.submit();

      expect(emitted).toHaveLength(1);
      expect(emitted[0].attachments.map((a) => a.kind)).toEqual(['file']);
      expect(component.attachmentDraft().records()).toHaveLength(0);
    });

    it('announces a removed file as a file and discards it', async () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      dropTarget.dispatchEvent(
        makeDragEvent('drop', [new File(['x'], 'notes.pdf', { type: 'application/pdf' })])
      );
      await flush();
      fixture.detectChanges();
      const staged = component.attachmentDraft().records()[0].staged;

      rootEl
        .querySelector<HTMLButtonElement>('[data-testid="composer-attachment-remove"]')!
        .click();

      expect(component.attachmentDraft().announcement()).toBe('File removed: notes.pdf');
      expect(staged?.discard).toHaveBeenCalledOnce();
    });
  });

  describe('attach menu (SPEED-74)', () => {
    type PickItem = 'composer-attach-files' | 'composer-attach-images';

    let uploads: FileAttachmentStub;

    function flush(): Promise<void> {
      return new Promise((resolve) => setTimeout(resolve, 0));
    }

    function setProject(name: string | null): void {
      (TestBed.inject(ChatStateService) as unknown as ChatStateStub).activeTabProject.set(name);
    }

    function attachButton(): HTMLButtonElement {
      return rootEl.querySelector<HTMLButtonElement>('[data-testid="composer-attach"]')!;
    }

    function pick(item: PickItem, files: File[]): void {
      const input = rootEl.querySelector<HTMLInputElement>('[data-testid="composer-file-picker"]')!;
      input.click = vi.fn<() => void>();
      attachButton().click();
      fixture.detectChanges();
      document.querySelector<HTMLButtonElement>(`[data-testid="${item}"]`)!.click();
      fixture.detectChanges();
      Object.defineProperty(input, 'files', { value: files, configurable: true });
      input.dispatchEvent(new Event('change'));
    }

    function errorText(): string | undefined {
      return rootEl.querySelector('[data-testid="composer-attachment-error"]')?.textContent?.trim();
    }

    const pdf = (): File => new File(['%PDF-1.7'], 'notes.pdf', { type: 'application/pdf' });
    const png = (): File => new File(['p'], 'shot.png', { type: 'image/png' });

    beforeEach(() => {
      uploads = TestBed.inject(FileAttachmentService) as unknown as FileAttachmentStub;
    });

    it('puts the "+" left of the message field', () => {
      const row = textarea().parentElement!;

      expect(row.firstElementChild?.tagName.toLowerCase()).toBe('app-attach-menu');
    });

    it('stages a picked file like a dropped one and renders its pill', async () => {
      setProject('acme');
      const file = pdf();

      pick('composer-attach-files', [file]);
      await flush();
      fixture.detectChanges();

      expect(uploads.stage).toHaveBeenCalledWith(file, 'acme', expect.any(AbortSignal));
      expect(
        rootEl.querySelector('[data-testid="composer-attachment-file"]')?.textContent
      ).toContain('notes.pdf');
      expect(errorText()).toBeUndefined();
    });

    it('stages every file of a multi-file pick in order', async () => {
      setProject('acme');

      pick('composer-attach-files', [
        new File(['a'], 'a.txt', { type: 'text/plain' }),
        new File(['b'], 'b.txt', { type: 'text/plain' }),
      ]);
      await flush();

      expect(uploads.stage.mock.calls.map(([f]) => f.name)).toEqual(['a.txt', 'b.txt']);
    });

    it('sends a picked image through the image pipeline and shows its preview', async () => {
      setProject('acme');
      const preprocess = vi
        .spyOn(TestBed.inject(ImagePreprocessorService), 'preprocess')
        .mockResolvedValue(makeStagedImage('shot.png'));
      const image = png();

      pick('composer-attach-files', [image]);
      await flush();
      fixture.detectChanges();

      expect(preprocess).toHaveBeenCalledWith(image, 'sonnet', 'acme');
      expect(uploads.stage).not.toHaveBeenCalled();
      const preview = rootEl.querySelector<HTMLImageElement>(
        '[data-testid="composer-attachment-strip"] img'
      );
      expect(preview?.getAttribute('src')).toBe('blob:shot.png');
    });

    it('attaches the images of a mixed "Attach images…" pick and names the rest', async () => {
      setProject('acme');
      vi.spyOn(TestBed.inject(ImagePreprocessorService), 'preprocess').mockResolvedValue(
        makeStagedImage('shot.png')
      );

      pick('composer-attach-images', [png(), pdf()]);
      await flush();
      fixture.detectChanges();

      expect(errorText()).toBe('Only images can be attached with Attach images…: notes.pdf');
      expect(uploads.stage).not.toHaveBeenCalled();
      expect(
        component
          .attachmentDraft()
          .records()
          .map((r) => [r.filename, r.kind])
      ).toEqual([['shot.png', 'image']]);
    });

    it('shows the same no-project error as a drop', () => {
      pick('composer-attach-files', [pdf()]);
      fixture.detectChanges();

      expect(errorText()).toBe('Select a project before attaching a file.');
      expect(uploads.stage).not.toHaveBeenCalled();
    });

    it('stages a file picked while a response streams and blocks its send, as a drop does', async () => {
      setProject('acme');
      fixture.componentRef.setInput('streaming', true);
      fixture.detectChanges();

      pick('composer-attach-files', [pdf()]);
      await flush();
      fixture.detectChanges();

      expect(uploads.stage).toHaveBeenCalledOnce();
      expect(component.attachmentDraft().records()).toHaveLength(1);
      expect(component.canSubmit()).toBe(false);
      expect(component.submitBlockedReason()).toBe(
        'Wait for the response to finish before sending an attachment.'
      );
    });

    it('explains a file blocked while the session starts', async () => {
      setProject('acme');
      fixture.componentRef.setInput('sendBlocked', () => true);
      fixture.detectChanges();

      pick('composer-attach-files', [pdf()]);
      await flush();
      fixture.detectChanges();

      expect(component.canSubmit()).toBe(false);
      expect(component.submitBlockedReason()).toBe(
        'Wait for the session to start before sending an attachment.'
      );
    });

    it('attaches the same file again after it was removed from the strip', async () => {
      setProject('acme');
      const file = pdf();
      pick('composer-attach-files', [file]);
      await flush();
      fixture.detectChanges();
      rootEl
        .querySelector<HTMLButtonElement>('[data-testid="composer-attachment-remove"]')!
        .click();

      pick('composer-attach-files', [file]);
      await flush();
      fixture.detectChanges();

      expect(uploads.stage).toHaveBeenCalledTimes(2);
      expect(
        component
          .attachmentDraft()
          .records()
          .map((r) => r.filename)
      ).toEqual(['notes.pdf']);
    });

    it('replaces the errors of an earlier drop', () => {
      const dropTarget = rootEl.querySelector('[appFileDrop]') as HTMLElement;
      dropTarget.dispatchEvent(makeDragEvent('drop', [{ directory: 'docs' }]));

      pick('composer-attach-images', [pdf()]);
      fixture.detectChanges();

      expect(errorText()).toBe('Only images can be attached with Attach images…: notes.pdf');
    });

    it('returns the caret to the message field after a pick', async () => {
      setProject('acme');
      attachButton().focus();

      pick('composer-attach-files', [pdf()]);
      await flush();

      expect(document.activeElement).toBe(textarea());
    });

    it('keeps a height the user dragged the field to, as a drop does', async () => {
      setProject('acme');
      component.onResizeStart();
      component.onResizeBy(120);
      const dragged = textarea().style.height;

      pick('composer-attach-files', [pdf()]);
      await flush();

      expect(dragged).not.toBe('');
      expect(textarea().style.height).toBe(dragged);
      expect(component.resizeValueNow()).not.toBeNull();
    });

    it('disables the "+" while the composer is disabled', () => {
      fixture.componentRef.setInput('disabled', true);
      fixture.detectChanges();

      expect(attachButton().disabled).toBe(true);
    });
  });

  describe('attachmentDraft binding (SPEED-785)', () => {
    function stripItems(): NodeListOf<HTMLLIElement> {
      return rootEl.querySelectorAll<HTMLLIElement>('[data-testid="composer-attachment-strip"] li');
    }

    async function addReady(draft: ComposerAttachments, filename: string): Promise<void> {
      await draft.add(new File(['x'], filename, { type: 'image/png' }), 'image', async () =>
        makeStagedImage(filename)
      );
    }

    it('renders only the bound draft, and swapping the input swaps the rendered strip', async () => {
      const draftA = component.attachmentDraft();
      await addReady(draftA, 'a.png');
      fixture.detectChanges();
      expect(stripItems()).toHaveLength(1);

      const draftB = new ComposerAttachments();
      fixture.componentRef.setInput('attachmentDraft', draftB);
      fixture.detectChanges();
      expect(stripItems()).toHaveLength(0);
      expect(draftA.records()).toHaveLength(1);
    });

    it('removing via the strip updates the bound draft and announces it', async () => {
      const draft = component.attachmentDraft();
      await addReady(draft, 'a.png');
      fixture.detectChanges();

      rootEl
        .querySelector<HTMLButtonElement>('[data-testid="composer-attachment-remove"]')!
        .click();
      fixture.detectChanges();

      expect(draft.records()).toHaveLength(0);
      expect(draft.announcement()).toBe('Image removed: a.png');
    });

    it('submit clears only the bound draft, not a previously bound one', async () => {
      const draftA = component.attachmentDraft();
      await addReady(draftA, 'a.png');
      fixture.detectChanges();

      const draftB = new ComposerAttachments();
      fixture.componentRef.setInput('attachmentDraft', draftB);
      await addReady(draftB, 'b.png');
      component.text.setValue('go');
      fixture.detectChanges();

      component.submit();

      expect(draftB.records()).toHaveLength(0);
      expect(draftA.records()).toHaveLength(1);
    });
  });
});

describe('ComposerComponent slash discovery with the real project and slash services', () => {
  const READY: AuthStatusResponse = {
    status: 'ready',
    api_key_configured: false,
    oauth_authenticated: true,
    needs_anthropic_auth: true,
    provider_configured: true,
  };

  let projectState: ProjectStateService;
  let slash: SlashService;
  let discoveries: number;

  beforeEach(() => {
    discoveries = 0;
    const tauri = new MockTauriService();
    tauri.invokeHandler = (cmd) => {
      if (cmd === 'get_pending_changes') return Promise.resolve(SETTLED_PENDING_CHANGES);
      if (cmd !== 'list_slash_commands') return Promise.resolve(undefined);
      discoveries++;
      return Promise.resolve({ commands: [], source: 'Init' });
    };
    TestBed.configureTestingModule({
      imports: [ComposerComponent],
      providers: [
        { provide: TauriService, useValue: tauri },
        { provide: LoggerService, useValue: makeMockLogger() },
      ],
    });
    projectState = TestBed.inject(ProjectStateService);
    slash = TestBed.inject(SlashService);
  });

  function mountComposer(): ComponentFixture<ComposerComponent> {
    const created = TestBed.createComponent(ComposerComponent);
    created.componentRef.setInput('attachmentDraft', new ComposerAttachments());
    created.detectChanges();
    return created;
  }

  async function signIn(): Promise<void> {
    projectState.forceUnconfigured('acme');
    projectState.applyAuthStatus('acme', READY);
    for (let i = 0; i < 10; i++) await Promise.resolve();
  }

  it('refreshes once per sign-in however many composers were mounted before', async () => {
    const refresh = vi.spyOn(slash, 'refresh');
    mountComposer().destroy();
    mountComposer().destroy();
    const live = mountComposer();

    await signIn();

    expect(refresh).toHaveBeenCalledTimes(1);
    expect(discoveries).toBe(1);
    live.destroy();
  });

  it('refreshes once per sign-in while no composer is mounted', async () => {
    mountComposer().destroy();

    await signIn();
    await signIn();

    expect(discoveries).toBe(2);
  });
});
