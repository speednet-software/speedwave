import { Injectable, computed, inject, signal } from '@angular/core';

import type { Language, TranscriptPrompt, TranscriptSession } from '../models/transcript';
import {
  builtInPrompt,
  composeTranscriptPrompt,
} from '../meeting-transcription/transcript-prompts';
import { TauriService } from './tauri.service';
import { getTranscriptPrompts, setTranscriptPrompts } from './tauri-commands.generated';

/** The user's chat prompts for a transcript, and the text each recording gets from them. */
@Injectable({ providedIn: 'root' })
export class TranscriptPromptsService {
  private readonly tauri = inject(TauriService);
  private readonly promptsSignal = signal<readonly TranscriptPrompt[]>([]);

  readonly prompts = this.promptsSignal.asReadonly();
  readonly asksWhich = computed(() => this.promptsSignal().length >= 2);

  /** Reads the saved list from the backend. */
  async refresh(): Promise<void> {
    this.promptsSignal.set(await getTranscriptPrompts<TranscriptPrompt[]>(this.tauri));
  }

  /**
   * Replaces the saved list; a refusal by the backend rejects with its message and changes nothing.
   * @param prompts - the whole list, in order.
   */
  async save(prompts: readonly TranscriptPrompt[]): Promise<void> {
    await setTranscriptPrompts<void>(this.tauri, { prompts });
    this.promptsSignal.set(prompts);
  }

  /**
   * The built-in prompt text.
   * @param language - the recording language.
   */
  builtInText(language: Language): string {
    return builtInPrompt(language);
  }

  /**
   * The text for the composer: the chosen prompt, else the first own prompt, else the built-in one.
   * @param session - the recording being attached.
   * @param choice - the prompt the user picked when there are several.
   */
  compose(session: TranscriptSession, choice?: TranscriptPrompt): string {
    return composeTranscriptPrompt(session, choice ?? this.promptsSignal()[0] ?? null);
  }
}
