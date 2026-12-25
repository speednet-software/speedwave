import { describe, it, expect } from 'vitest';
import {
  TRANSCRIPT_PROMPT_TEXT_MAX_CHARS,
  builtInPrompt,
  composeTranscriptPrompt,
  promptErrors,
  trimmedLength,
  trimmedText,
} from './transcript-prompts';
import { makeTranscriptSession } from '../testing/transcript-session';
import type { Segment, TranscriptPrompt } from '../models/transcript';

const own: TranscriptPrompt = { name: 'Weekly', text: 'Summarise the week.' };

function diarized(
  language: 'pl' | 'en',
  named: Record<string, string> = {},
  segments: Segment[] = [seg(1)]
) {
  return makeTranscriptSession({
    language,
    final_segments: segments,
    named_speakers: named,
    models_used: { live: null, finalize: 'large-v3', diarization: 'nemotron' },
  });
}

function seg(speaker_id: number): Segment {
  return {
    start: { secs: 0, nanos: 0 },
    end: { secs: 1, nanos: 0 },
    text: 'x',
    words: [],
    source: 'system',
    speaker_id,
  };
}

describe('builtInPrompt', () => {
  it('is the Polish text for pl', () => {
    expect(builtInPrompt('pl')).toBe(
      'W załączniku transkrypt spotkania. Przygotuj zwięzłe podsumowanie: najważniejsze wątki, ' +
        'podjęte decyzje i listę zadań (kto, co, na kiedy — jeśli padło). ' +
        'Transkrypt może zawierać błędy rozpoznawania mowy; niejasne fragmenty oznacz.'
    );
  });

  it('is the English text for en', () => {
    expect(builtInPrompt('en')).toBe(
      'Attached is a meeting transcript. Write a concise summary: key topics, decisions made, ' +
        'and an action item list (who, what, by when — where stated). ' +
        'The transcript may contain speech-recognition errors; flag unclear fragments.'
    );
  });
});

describe('composeTranscriptPrompt', () => {
  it('uses the built-in text in the recording language when there is no prompt', () => {
    expect(composeTranscriptPrompt(makeTranscriptSession({ language: 'en' }), null)).toBe(
      builtInPrompt('en')
    );
    expect(composeTranscriptPrompt(makeTranscriptSession({ language: 'pl' }), null)).toBe(
      builtInPrompt('pl')
    );
  });

  it('uses the own text as it is, whatever the recording language', () => {
    expect(composeTranscriptPrompt(makeTranscriptSession({ language: 'en' }), own)).toBe(
      'Summarise the week.'
    );
  });

  it('appends the speaker-labels sentence to the built-in text under diarization', () => {
    expect(composeTranscriptPrompt(diarized('en'), null)).toBe(
      builtInPrompt('en') +
        " 'Speaker N' labels are approximate; assign names only on evidence in the text " +
        'and flag uncertain attributions.'
    );
  });

  it('appends the speaker-labels sentence in the recording language to an own prompt', () => {
    expect(composeTranscriptPrompt(diarized('pl'), own)).toBe(
      'Summarise the week.' +
        " Etykiety 'Speaker N' są przybliżone; imiona przypisuj tylko na podstawie treści " +
        'i zaznacz niepewne przypisania.'
    );
  });

  it('describes named and unnamed speakers after an own prompt', () => {
    const text = composeTranscriptPrompt(diarized('en', { '1': 'Marta' }, [seg(1), seg(2)]), own);
    expect(text).toBe(
      'Summarise the week.' +
        ' Speaker names (Marta) were set by the user: treat them as certain.' +
        ' Speaker 2 is unnamed; refer to that speaker by the label and do not guess a name.' +
        ' Labels are approximate: one person can get two labels and one label can cover two people.'
    );
  });
});

describe('promptErrors', () => {
  const ok = (name: string): TranscriptPrompt => ({ name, text: 'text' });

  it('reports nothing for a valid list', () => {
    expect(promptErrors([ok('A'), ok('B')])).toEqual([{}, {}]);
  });

  it('asks for a name and a text', () => {
    expect(promptErrors([{ name: '  ', text: '\n' }])).toEqual([
      { name: 'Name is required', text: 'Prompt text is required' },
    ]);
  });

  it('counts characters after trimming', () => {
    const name = 'n'.repeat(60);
    const text = 't'.repeat(TRANSCRIPT_PROMPT_TEXT_MAX_CHARS);
    expect(promptErrors([{ name: ` ${name} `, text: ` ${text} ` }])).toEqual([{}]);
    expect(promptErrors([{ name: name + 'n', text: text + 't' }])).toEqual([
      {
        name: 'Name can have up to 60 characters',
        text: 'Prompt text can have up to 10,000 characters',
      },
    ]);
  });

  it('counts characters like the backend: code points, after trimming the same padding', () => {
    const emoji = '\u{1F600}';
    expect(promptErrors([{ name: emoji.repeat(60), text: emoji.repeat(10000) }])).toEqual([{}]);
    expect(promptErrors([{ name: emoji.repeat(61), text: emoji.repeat(10001) }])).toEqual([
      {
        name: 'Name can have up to 60 characters',
        text: 'Prompt text can have up to 10,000 characters',
      },
    ]);
    expect(promptErrors([{ name: '\u0085n\u0085', text: '\ufefft\ufeff' }])).toEqual([{}]);
    expect(promptErrors([{ name: '\ufeff', text: '\u0085' }])[0]).toEqual({
      name: 'Name is required',
      text: 'Prompt text is required',
    });
  });

  it('flags a repeated name on the later prompt, ignoring case and edge whitespace', () => {
    expect(promptErrors([ok('Daily'), ok(' daily ')])).toEqual([
      {},
      { name: 'Another prompt already has this name' },
    ]);
  });
});

describe('trimmedLength', () => {
  it('counts code points of the trimmed text', () => {
    expect(trimmedLength('  \u{1F600}a \n')).toBe(2);
    expect(trimmedLength('')).toBe(0);
  });
});

describe('trimmedText', () => {
  it('trims a long run of whitespace in linear time', () => {
    const padded = 'a' + ' '.repeat(200_000) + 'b';
    const started = performance.now();
    expect(trimmedText(padded)).toBe(padded);
    expect(performance.now() - started).toBeLessThan(1000);
  });

  it('trims the characters the backend trims, at both ends only', () => {
    expect(trimmedText('\u0085\ufeff \u00a0a b\u2028\ufeff\u0085')).toBe('a b');
    expect(trimmedText('   ')).toBe('');
  });
});
