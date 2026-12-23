import { describe, it, expect, vi, beforeEach } from 'vitest';
import { signal } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { TranscriptPromptsCardComponent } from './transcript-prompts-card.component';
import { TranscriptPromptsService } from '../../services/transcript-prompts.service';
import { SettingsDirtyService } from '../settings-dirty.service';
import type { Language, TranscriptPrompt } from '../../models/transcript';

const weekly: TranscriptPrompt = { name: 'Weekly', text: 'Summarise the week.\nShort.' };
const retro: TranscriptPrompt = { name: 'Retro', text: 'List what went well.' };

describe('TranscriptPromptsCardComponent', () => {
  let fixture: ComponentFixture<TranscriptPromptsCardComponent>;
  let el: HTMLElement;
  let saved: ReturnType<typeof signal<readonly TranscriptPrompt[]>>;
  let svc: {
    prompts: typeof saved;
    refresh: ReturnType<typeof vi.fn>;
    save: ReturnType<typeof vi.fn>;
    builtInText: (language: Language) => string;
  };
  let dirty: SettingsDirtyService;

  function q<T extends HTMLElement = HTMLElement>(id: string): T {
    return el.querySelector<T>(`[data-testid="${id}"]`) as T;
  }

  async function settle(): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();
  }

  async function click(id: string): Promise<void> {
    q(id).click();
    await settle();
  }

  async function type(id: string, value: string): Promise<void> {
    const field = q<HTMLInputElement | HTMLTextAreaElement>(id);
    field.value = value;
    field.dispatchEvent(new Event('input'));
    await settle();
  }

  async function open(initial: TranscriptPrompt[]): Promise<void> {
    saved.set(initial);
    fixture = TestBed.createComponent(TranscriptPromptsCardComponent);
    el = fixture.nativeElement;
    fixture.detectChanges();
    await settle();
  }

  beforeEach(() => {
    saved = signal<readonly TranscriptPrompt[]>([]);
    svc = {
      prompts: saved,
      refresh: vi.fn(async () => undefined),
      save: vi.fn(async (prompts: readonly TranscriptPrompt[]) => saved.set(prompts)),
      builtInText: (language) => `built-in ${language}`,
    };
    TestBed.configureTestingModule({
      providers: [{ provide: TranscriptPromptsService, useValue: svc }],
    });
    dirty = TestBed.inject(SettingsDirtyService);
  });

  it('is the target of the Manage prompts link', async () => {
    await open([]);
    expect(el.querySelector('#section-transcription-prompts')).not.toBeNull();
  });

  it('says the built-in prompt applies and previews both texts when the list is empty', async () => {
    await open([]);
    expect(q('prompts-empty').textContent).toContain('built-in prompt');
    const preview = q('prompts-builtin');
    expect(preview.textContent).toContain('Show built-in prompt');
    expect(preview.textContent).toContain('built-in pl');
    expect(preview.textContent).toContain('built-in en');
    expect(q('prompt-row-0')).toBeNull();
  });

  it('lists each prompt with its name and the first line of its text', async () => {
    await open([weekly, retro]);
    expect(q('prompt-row-0').textContent).toContain('Weekly');
    expect(q('prompt-row-0').textContent).toContain('Summarise the week.');
    expect(q('prompt-row-0').textContent).not.toContain('Short.');
    expect(q('prompt-row-1').textContent).toContain('Retro');
    expect(q('prompts-empty')).toBeNull();
  });

  it('opens one editor at a time', async () => {
    await open([weekly, retro]);
    await click('prompt-edit-0');
    expect(q<HTMLInputElement>('prompt-name-0').value).toBe('Weekly');
    await click('prompt-edit-1');
    expect(q('prompt-name-0')).toBeNull();
    expect(q<HTMLInputElement>('prompt-name-1').value).toBe('Retro');
  });

  it('moves a prompt down and announces the new position', async () => {
    await open([weekly, retro]);
    await click('prompt-down-0');
    expect(q('prompt-row-0').textContent).toContain('Retro');
    expect(q('prompt-row-1').textContent).toContain('Weekly');
    expect(q('prompts-announcement').textContent).toContain('Weekly moved to position 2 of 2');
    await click('prompt-up-1');
    expect(q('prompts-announcement').textContent).toContain('Weekly moved to position 1 of 2');
  });

  it('removes a prompt at once, offers Undo, and drops it on Save', async () => {
    await open([weekly, retro]);
    await click('prompt-delete-0');
    expect(q('prompt-row-0').textContent).toContain('Removed');
    await click('prompt-undo-0');
    expect(q('prompt-row-0').textContent).toContain('Weekly');
    expect(q('prompts-unsaved')).toBeNull();
    await click('prompt-delete-0');
    await click('prompts-save');
    expect(svc.save).toHaveBeenCalledWith([retro]);
  });

  describe('insert built-in text', () => {
    it('puts the chosen language into an empty field', async () => {
      await open([{ name: 'Mine', text: 'x' }]);
      await click('prompt-edit-0');
      await type('prompt-text-0', '');
      await click('prompt-insert-0');
      await click('prompt-insert-en-0');
      expect(q<HTMLTextAreaElement>('prompt-text-0').value).toBe('built-in en');
    });

    it('appends after what is written and never overwrites it', async () => {
      await open([retro]);
      await click('prompt-edit-0');
      await click('prompt-insert-0');
      await click('prompt-insert-pl-0');
      expect(q<HTMLTextAreaElement>('prompt-text-0').value).toBe(
        'List what went well.\n\nbuilt-in pl'
      );
    });
  });

  describe('validation', () => {
    it('names a prompt with unusual padding by its trimmed name', async () => {
      await open([{ name: '\u0085Weekly\u0085', text: '\u0085First line\nSecond' }]);
      expect(q('prompt-row-0').textContent).toContain('Weekly');
      expect(q('prompt-row-0').textContent).toContain('First line');
      expect(q('prompt-row-0').textContent).not.toContain('\u0085');
    });

    it('shows the error at the field once the row is closed, and disables Save with a reason', async () => {
      await open([retro]);
      await click('prompt-edit-0');
      await type('prompt-name-0', '  ');
      await click('prompt-done-0');
      await click('prompt-edit-0');
      expect(q('prompt-name-error-0').textContent).toContain('Name is required');
      expect(q<HTMLButtonElement>('prompts-save').disabled).toBe(true);
      expect(q('prompts-save-hint').textContent).toContain('Fix the highlighted fields');
    });

    it('explains a disabled Save, pointing at highlights only when there are some', async () => {
      await open([retro]);
      await click('prompts-add');
      expect(q<HTMLButtonElement>('prompts-save').disabled).toBe(true);
      expect(q('prompts-save-hint').textContent).toContain('Complete the open prompt to save');
      expect(q('prompt-name-error-1')).toBeNull();
      await click('prompt-done-1');
      expect(q('prompts-save-hint').textContent).toContain('Fix the highlighted fields to save');
      expect(q('prompt-row-1').textContent).toContain('Name is required');
    });

    it('counts code points in the character counter, after trimming', async () => {
      await open([{ name: 'n', text: '\u{1F600}'.repeat(9000) + '   ' }]);
      await click('prompt-edit-0');
      expect(el.textContent).toContain('9000 / 10,000');
    });

    it('flags a repeated name', async () => {
      await open([weekly, retro]);
      await click('prompt-edit-1');
      await type('prompt-name-1', ' weekly');
      await click('prompt-done-1');
      expect(q('prompt-row-1').textContent).toContain('Another prompt already has this name');
    });

    it('keeps Undo from restoring a prompt past the limit', async () => {
      await open(Array.from({ length: 20 }, (_, i) => ({ name: `P${i}`, text: 't' })));
      await click('prompt-delete-0');
      await click('prompts-add');
      expect(q<HTMLButtonElement>('prompt-undo-0').disabled).toBe(true);
      q('prompt-undo-0').click();
      await settle();
      expect(q('prompt-row-0').textContent).toContain('Removed');
    });

    it('disables Add prompt at the limit', async () => {
      await open(Array.from({ length: 20 }, (_, i) => ({ name: `P${i}`, text: 't' })));
      expect(q<HTMLButtonElement>('prompts-add').disabled).toBe(true);
      expect(el.textContent).toContain('20 of 20 prompts');
    });
  });

  describe('when the saved list cannot be read', () => {
    it('shows the error with no editor and no Save, and Retry reads it again', async () => {
      svc.refresh.mockRejectedValueOnce('config.json: unreadable');
      await open([weekly]);
      expect(q('prompts-load-error').textContent).toContain('config.json: unreadable');
      expect(q('prompts-save')).toBeNull();
      expect(q('prompts-add')).toBeNull();
      expect(q('prompt-row-0')).toBeNull();
      await click('prompts-retry');
      expect(q('prompts-load-error')).toBeNull();
      expect(q('prompt-row-0').textContent).toContain('Weekly');
    });
  });

  describe('saving', () => {
    it('adds a prompt, saves the list and shows what the backend stored', async () => {
      svc.save.mockImplementation(async (prompts: readonly TranscriptPrompt[]) =>
        saved.set(prompts.map((p) => ({ name: p.name.trim(), text: p.text.trim() })))
      );
      await open([weekly]);
      await click('prompts-add');
      await type('prompt-name-1', ' Retro ');
      await type('prompt-text-1', ' List what went well. ');
      expect(q('prompts-unsaved')).not.toBeNull();
      await click('prompts-save');
      expect(svc.save).toHaveBeenCalledWith([
        weekly,
        { name: ' Retro ', text: ' List what went well. ' },
      ]);
      expect(q('prompts-unsaved')).toBeNull();
      expect(q('prompts-saved')).not.toBeNull();
      await click('prompt-edit-1');
      expect(q<HTMLInputElement>('prompt-name-1').value).toBe('Retro');
    });

    it('shows the error Rust returns and keeps the edits', async () => {
      svc.save.mockRejectedValueOnce('prompt 1: the name is already used');
      await open([weekly]);
      await click('prompt-edit-0');
      await type('prompt-name-0', 'Other');
      await click('prompts-save');
      expect(q('prompts-save-error').textContent).toContain('prompt 1: the name is already used');
      expect(q('prompts-unsaved')).not.toBeNull();
      expect(q<HTMLInputElement>('prompt-name-0').value).toBe('Other');
    });

    it('goes back to the saved list on Discard', async () => {
      await open([weekly]);
      await click('prompt-delete-0');
      await click('prompts-discard');
      expect(q('prompt-row-0').textContent).toContain('Weekly');
      expect(q('prompts-unsaved')).toBeNull();
    });
  });

  describe('leaving Settings', () => {
    it('registers as dirty after an edit and saves through the leave guard', async () => {
      await open([weekly]);
      expect(dirty.hasDirty()).toBe(false);
      await click('prompt-delete-0');
      expect(dirty.dirtySectionNames()).toEqual(['Meeting transcription prompts']);
      expect(await dirty.saveDirtySections()).toBe(true);
      expect(svc.save).toHaveBeenCalledWith([]);
    });

    it('refuses to save an invalid list through the guard', async () => {
      await open([weekly]);
      await click('prompts-add');
      expect(await dirty.saveDirtySections()).toBe(false);
      expect(svc.save).not.toHaveBeenCalled();
    });

    it('unregisters when destroyed', async () => {
      await open([weekly]);
      await click('prompt-delete-0');
      fixture.destroy();
      expect(dirty.hasDirty()).toBe(false);
    });
  });
});
