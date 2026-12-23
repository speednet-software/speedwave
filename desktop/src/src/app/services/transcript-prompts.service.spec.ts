import { describe, it, expect, beforeEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { TranscriptPromptsService } from './transcript-prompts.service';
import { TauriService } from './tauri.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { makeTranscriptSession } from '../testing/transcript-session';
import type { TranscriptPrompt } from '../models/transcript';

const weekly: TranscriptPrompt = { name: 'Weekly', text: 'Summarise the week.' };
const retro: TranscriptPrompt = { name: 'Retro', text: 'List what went well.' };

describe('TranscriptPromptsService', () => {
  let svc: TranscriptPromptsService;
  let tauri: MockTauriService;
  let calls: { cmd: string; args?: Record<string, unknown> }[];
  let stored: TranscriptPrompt[];

  beforeEach(() => {
    stored = [];
    calls = [];
    tauri = new MockTauriService();
    tauri.invokeHandler = async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'get_transcript_prompts') return stored;
      if (cmd === 'set_transcript_prompts') {
        stored = (args as { prompts: TranscriptPrompt[] }).prompts;
      }
      return undefined;
    };
    TestBed.configureTestingModule({ providers: [{ provide: TauriService, useValue: tauri }] });
    svc = TestBed.inject(TranscriptPromptsService);
  });

  it('holds no prompts until it has read them', () => {
    expect(svc.prompts()).toEqual([]);
  });

  it('reads the saved list from the backend', async () => {
    stored = [weekly, retro];
    await svc.refresh();
    expect(svc.prompts()).toEqual([weekly, retro]);
  });

  it('saves the list and serves it to the next compose', async () => {
    await svc.save([weekly, retro]);
    expect(calls[0]).toEqual({ cmd: 'set_transcript_prompts', args: { prompts: [weekly, retro] } });
    expect(svc.prompts()).toEqual([weekly, retro]);
  });

  it('serves what the backend stored, which is the list trimmed', async () => {
    tauri.invokeHandler = async (cmd, args) => {
      if (cmd === 'set_transcript_prompts') {
        stored = (args as { prompts: TranscriptPrompt[] }).prompts.map((p) => ({
          name: p.name.trim(),
          text: p.text.trim(),
        }));
      }
      return cmd === 'get_transcript_prompts' ? stored : undefined;
    };
    await svc.save([{ name: ' Weekly ', text: ' Summarise the week. \n' }]);
    expect(svc.prompts()).toEqual([weekly]);
  });

  it('saves although the backend cannot be read back afterwards, serving the trimmed list', async () => {
    tauri.invokeHandler = async (cmd) => {
      if (cmd === 'get_transcript_prompts') throw 'unreadable';
      return undefined;
    };
    await svc.save([{ name: ' Weekly ', text: ' Summarise the week. ' }]);
    expect(svc.prompts()).toEqual([{ name: 'Weekly', text: 'Summarise the week.' }]);
  });

  it('keeps the previous list and rethrows the backend error when a save fails', async () => {
    stored = [weekly];
    await svc.refresh();
    tauri.invokeHandler = async () => {
      throw 'prompt 1: the name is already used';
    };
    await expect(svc.save([weekly, weekly])).rejects.toBe('prompt 1: the name is already used');
    expect(svc.prompts()).toEqual([weekly]);
  });

  it('asks which prompt to use only when there are two or more', async () => {
    expect(svc.asksWhich()).toBe(false);
    await svc.save([weekly]);
    expect(svc.asksWhich()).toBe(false);
    await svc.save([weekly, retro]);
    expect(svc.asksWhich()).toBe(true);
  });

  it('composes the built-in prompt in the recording language when the list is empty', () => {
    expect(svc.compose(makeTranscriptSession({ language: 'en' }))).toBe(svc.builtInText('en'));
    expect(svc.compose(makeTranscriptSession({ language: 'pl' }))).toBe(svc.builtInText('pl'));
  });

  it('composes the only own prompt without a choice', async () => {
    await svc.save([weekly]);
    expect(svc.compose(makeTranscriptSession())).toBe('Summarise the week.');
  });

  it('composes the chosen prompt when there are several', async () => {
    await svc.save([weekly, retro]);
    expect(svc.compose(makeTranscriptSession(), retro)).toBe('List what went well.');
  });

  it('appends the speaker sentence to an own prompt for a diarized recording', async () => {
    await svc.save([weekly]);
    const session = makeTranscriptSession({
      language: 'en',
      models_used: { live: null, finalize: 'large-v3', diarization: 'nemotron' },
    });
    expect(svc.compose(session)).toMatch(
      /^Summarise the week\. 'Speaker N' labels are approximate/
    );
  });
});
