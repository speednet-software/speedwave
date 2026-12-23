import type { Language, TranscriptPrompt, TranscriptSession } from '../models/transcript';
import { effectiveSegments } from '../models/transcript';
import { speakersOf, uniqueSpeakerNames } from './speaker-names';

export const MAX_TRANSCRIPT_PROMPTS = 20;
const TRANSCRIPT_PROMPT_NAME_MAX_CHARS = 60;
export const TRANSCRIPT_PROMPT_TEXT_MAX_CHARS = 10000;
export const TRANSCRIPT_PROMPTS_FRAGMENT = 'section-transcription-prompts';

const PADDING = /[\s\u0085]/;

const BUILT_IN_PROMPTS: Record<Language, string> = {
  pl:
    'W załączniku transkrypt spotkania. Przygotuj zwięzłe podsumowanie: najważniejsze wątki, ' +
    'podjęte decyzje i listę zadań (kto, co, na kiedy — jeśli padło). ' +
    'Transkrypt może zawierać błędy rozpoznawania mowy; niejasne fragmenty oznacz.',
  en:
    'Attached is a meeting transcript. Write a concise summary: key topics, decisions made, ' +
    'and an action item list (who, what, by when — where stated). ' +
    'The transcript may contain speech-recognition errors; flag unclear fragments.',
};

const SPEAKER_LABELS_PROMPT: Record<Language, string> = {
  pl:
    " Etykiety 'Speaker N' są przybliżone; imiona przypisuj tylko na podstawie treści " +
    'i zaznacz niepewne przypisania.',
  en:
    " 'Speaker N' labels are approximate; assign names only on evidence in the text " +
    'and flag uncertain attributions.',
};

interface NamedSpeakersText {
  named: (names: string) => string;
  one: (label: string) => string;
  many: (labels: string) => string;
  approximate: string;
}

const NAMED_SPEAKERS_PROMPT: Record<Language, NamedSpeakersText> = {
  pl: {
    named: (names) => ` Imiona mówców (${names}) podał użytkownik: traktuj je jako pewne.`,
    one: (label) => ` ${label} nie ma imienia; nazywaj tę osobę tą etykietą i nie zgaduj imienia.`,
    many: (labels) =>
      ` ${labels} nie mają imion; nazywaj te osoby ich etykietami i nie zgaduj imion.`,
    approximate:
      ' Etykiety są przybliżone: jedna osoba może dostać dwie etykiety, a jedna etykieta może ' +
      'objąć dwie osoby.',
  },
  en: {
    named: (names) => ` Speaker names (${names}) were set by the user: treat them as certain.`,
    one: (label) =>
      ` ${label} is unnamed; refer to that speaker by the label and do not guess a name.`,
    many: (labels) =>
      ` ${labels} are unnamed; refer to them by their labels and do not guess names.`,
    approximate:
      ' Labels are approximate: one person can get two labels and one label can cover two people.',
  },
};

/** The errors of one draft prompt. */
export interface PromptErrors {
  name?: string;
  text?: string;
}

/**
 * The built-in prompt text.
 * @param language - the recording language.
 */
export function builtInPrompt(language: Language): string {
  return BUILT_IN_PROMPTS[language];
}

/**
 * The composer text for a recording.
 * @param session - the recording.
 * @param prompt - the chosen prompt.
 */
export function composeTranscriptPrompt(
  session: TranscriptSession,
  prompt: TranscriptPrompt | null
): string {
  const text = prompt ? prompt.text : BUILT_IN_PROMPTS[session.language];
  return text + (session.models_used.diarization ? speakerLabelsPrompt(session) : '');
}

/**
 * A prompt list as the backend stores it.
 * @param prompts - the list.
 */
export function trimmedPrompts(prompts: readonly TranscriptPrompt[]): TranscriptPrompt[] {
  return prompts.map(({ name, text }) => ({ name: trimmedText(name), text: trimmedText(text) }));
}

/**
 * Early feedback for a draft list.
 * @param prompts - the drafts.
 */
export function promptErrors(prompts: readonly TranscriptPrompt[]): PromptErrors[] {
  const seen = new Set<string>();
  return prompts.map((prompt) => {
    const key = trimmedText(prompt.name).toLowerCase();
    const errors: PromptErrors = {
      ...nameError(prompt.name, seen.has(key)),
      ...textError(prompt.text),
    };
    seen.add(key);
    return errors;
  });
}

/**
 * The backend's character count of a text.
 * @param text - a prompt name or text.
 */
export function trimmedLength(text: string): number {
  return [...trimmedText(text)].length;
}

/**
 * A prompt name or text without its padding.
 * @param text - the text.
 */
export function trimmedText(text: string): string {
  let start = 0;
  let end = text.length;
  while (start < end && PADDING.test(text[start])) start++;
  while (end > start && PADDING.test(text[end - 1])) end--;
  return text.slice(start, end);
}

function speakerLabelsPrompt(session: TranscriptSession): string {
  const speakers = speakersOf(effectiveSegments(session), session.named_speakers ?? {});
  const named = speakers.flatMap((s) => (s.name ? [s.name] : []));
  const text = NAMED_SPEAKERS_PROMPT[session.language];
  let sentence = SPEAKER_LABELS_PROMPT[session.language];
  if (named.length > 0) {
    const unnamed = speakers
      .filter((s) => !s.name)
      .sort((a, b) => a.id - b.id)
      .map((s) => s.label);
    sentence =
      text.named(uniqueSpeakerNames(named).join(', ')) +
      unnamedSentence(text, unnamed) +
      text.approximate;
  }
  return sentence;
}

function unnamedSentence(text: NamedSpeakersText, unnamed: string[]): string {
  let sentence = '';
  if (unnamed.length === 1) sentence = text.one(unnamed[0]);
  else if (unnamed.length > 1) sentence = text.many(unnamed.join(', '));
  return sentence;
}

function nameError(name: string, repeated: boolean): Pick<PromptErrors, 'name'> {
  const length = trimmedLength(name);
  let message: string | undefined;
  if (length === 0) message = 'Name is required';
  else if (length > TRANSCRIPT_PROMPT_NAME_MAX_CHARS)
    message = `Name can have up to ${TRANSCRIPT_PROMPT_NAME_MAX_CHARS} characters`;
  else if (repeated) message = 'Another prompt already has this name';
  return message === undefined ? {} : { name: message };
}

function textError(text: string): Pick<PromptErrors, 'text'> {
  const length = trimmedLength(text);
  let message: string | undefined;
  if (length === 0) message = 'Prompt text is required';
  else if (length > TRANSCRIPT_PROMPT_TEXT_MAX_CHARS)
    message = `Prompt text can have up to ${TRANSCRIPT_PROMPT_TEXT_MAX_CHARS.toLocaleString('en-US')} characters`;
  return message === undefined ? {} : { text: message };
}
