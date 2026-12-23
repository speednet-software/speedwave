import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ApplicationRef } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { Dialog } from '@angular/cdk/dialog';
import { Router, provideRouter } from '@angular/router';
import { openPromptPicker } from './prompt-picker.component';
import type { TranscriptPrompt } from '../../models/transcript';

const weekly: TranscriptPrompt = { name: 'Weekly', text: 'Summarise the week.' };
const retro: TranscriptPrompt = { name: 'Retro', text: 'List what went well.' };
const review: TranscriptPrompt = { name: 'Review', text: 'Review the decisions.' };

function q<T extends HTMLElement = HTMLElement>(id: string): T {
  return document.querySelector(`[data-testid="${id}"]`) as T;
}

describe('PromptPicker', () => {
  let dialog: Dialog;
  let trigger: HTMLButtonElement;
  let result: Promise<TranscriptPrompt | undefined>;

  let scrollIntoView: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    scrollIntoView = vi.fn();
    Object.defineProperty(Element.prototype, 'scrollIntoView', {
      value: scrollIntoView,
      configurable: true,
    });
  });

  async function flush(): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, 0));
    TestBed.inject(ApplicationRef).tick();
  }

  async function open(prompts: TranscriptPrompt[] = [weekly, retro, review]): Promise<void> {
    trigger = document.createElement('button');
    document.body.appendChild(trigger);
    trigger.focus();
    result = openPromptPicker(dialog, { prompts, target: 'new-chat' }, trigger);
    await flush();
  }

  async function press(key: string): Promise<void> {
    q('prompt-picker-list').dispatchEvent(
      new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
    );
    await flush();
  }

  function activeName(): string {
    const active = document.querySelector('[role="option"][aria-selected="true"]');
    return active?.textContent?.trim() ?? '';
  }

  beforeEach(() => {
    TestBed.configureTestingModule({ providers: [provideRouter([])] });
    dialog = TestBed.inject(Dialog);
  });

  afterEach(() => {
    dialog.closeAll();
    trigger.remove();
  });

  it('opens a modal dialog on the first prompt, with its full text beside the list', async () => {
    await open();
    const panel = document.querySelector('[role="dialog"]') as HTMLElement;
    expect(panel.getAttribute('aria-modal')).toBe('true');
    expect(panel.getAttribute('aria-labelledby')).toBe('prompt-picker-title');
    expect(document.getElementById('prompt-picker-title')?.textContent).toContain(
      'Choose a prompt'
    );
    expect(q('prompt-picker-kicker').textContent).toContain('attach to new chat');
    expect(
      Array.from(document.querySelectorAll('[role="option"]')).map((o) => o.textContent?.trim())
    ).toEqual(['Weekly', 'Retro', 'Review']);
    expect(activeName()).toBe('Weekly');
    expect(q('prompt-picker-preview').textContent).toContain('Summarise the week.');
    expect(document.activeElement).toBe(q('prompt-picker-list'));
    expect(q('prompt-picker-list').getAttribute('aria-activedescendant')).toBe(
      document.querySelector('[role="option"][aria-selected="true"]')?.id
    );
  });

  it('follows the arrow keys with the preview and wraps around', async () => {
    await open();
    await press('ArrowDown');
    expect(activeName()).toBe('Retro');
    expect(q('prompt-picker-preview').textContent).toContain('List what went well.');
    await press('ArrowUp');
    await press('ArrowUp');
    expect(activeName()).toBe('Review');
    await press('ArrowDown');
    expect(activeName()).toBe('Weekly');
  });

  it('scrolls the active option into view when it changes', async () => {
    await open();
    scrollIntoView.mockClear();
    await press('ArrowDown');
    expect(scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' });
    expect((scrollIntoView.mock.contexts.at(-1) as HTMLElement).id).toBe('prompt-picker-option-1');
  });

  it('jumps with Home and End', async () => {
    await open();
    await press('End');
    expect(activeName()).toBe('Review');
    await press('Home');
    expect(activeName()).toBe('Weekly');
  });

  it('jumps to the name that starts with the typed letters', async () => {
    await open();
    await press('r');
    expect(activeName()).toBe('Retro');
    await press('e');
    await press('v');
    expect(activeName()).toBe('Review');
  });

  it('chooses the active prompt on Enter', async () => {
    await open();
    await press('ArrowDown');
    await press('Enter');
    expect(await result).toEqual(retro);
  });

  it('chooses a prompt on double click', async () => {
    await open();
    const options = document.querySelectorAll('[role="option"]');
    options[2].dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
    expect(await result).toEqual(review);
  });

  it('chooses the active prompt with the Attach button', async () => {
    await open();
    await press('End');
    q('prompt-picker-attach').click();
    expect(await result).toEqual(review);
  });

  it('chooses nothing on Escape and gives focus back to the button that opened it', async () => {
    await open();
    q('prompt-picker-list').dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Escape', keyCode: 27, bubbles: true })
    );
    expect(await result).toBeUndefined();
    await flush();
    expect(document.activeElement).toBe(trigger);
  });

  it('chooses nothing on Cancel', async () => {
    await open();
    q('prompt-picker-cancel').click();
    expect(await result).toBeUndefined();
  });

  it('opens the prompts card in Settings from Manage prompts and chooses nothing', async () => {
    await open();
    const router = TestBed.inject(Router);
    const navigated = new Promise<string>((resolve) =>
      router.events.subscribe((e) => {
        if ('urlAfterRedirects' in e) resolve(e.urlAfterRedirects as string);
      })
    );
    router.resetConfig([{ path: 'settings', children: [] }]);
    q('prompt-picker-manage').click();
    expect(await result).toBeUndefined();
    expect(await navigated).toBe('/settings#section-transcription-prompts');
  });
});
