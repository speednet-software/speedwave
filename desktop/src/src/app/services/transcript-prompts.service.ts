import { Injectable, computed, inject, signal } from '@angular/core';

import type { Language, TranscriptPrompt, TranscriptSession } from '../models/transcript';
import {
  builtInPrompt,
  composeTranscriptPrompt,
  trimmedPrompts,
} from '../meeting-transcription/transcript-prompts';
import { TauriService } from './tauri.service';
import { getTranscriptPrompts, setTranscriptPrompts } from './tauri-commands.generated';

/** The user's chat prompts. */
@Injectable({ providedIn: 'root' })
export class TranscriptPromptsService {
  private readonly tauri = inject(TauriService);
  private readonly promptsSignal = signal<readonly TranscriptPrompt[]>([]);

  readonly prompts = this.promptsSignal.asReadonly();
  readonly asksWhich = computed(() => this.promptsSignal().length >= 2);

  /** Reads the saved list. */
  async refresh(): Promise<void> {
    this.promptsSignal.set(await getTranscriptPrompts<TranscriptPrompt[]>(this.tauri));
  }

  /**
   * Replaces the saved list.
   * @param prompts - the list.
   */
  async save(prompts: readonly TranscriptPrompt[]): Promise<void> {
    await setTranscriptPrompts<void>(this.tauri, { prompts });
    this.promptsSignal.set(trimmedPrompts(prompts));
  }

  /**
   * The built-in prompt text.
   * @param language - the recording language.
   */
  builtInText(language: Language): string {
    return builtInPrompt(language);
  }

  /**
   * The text for the composer.
   * @param session - the recording.
   * @param choice - the chosen prompt.
   */
  compose(session: TranscriptSession, choice?: TranscriptPrompt): string {
    return composeTranscriptPrompt(session, choice ?? this.promptsSignal()[0] ?? null);
  }
}
