export const FOOTER_PLAIN_TEXT = 'Sent using Speedwave';

const FOOTER_MRKDWN = '*Sent using* Speedwave';
const ENTITIES: Record<string, string> = { lt: '<', gt: '>', amp: '&' };
const QUOTE_RE = /^>\s?(.*)$/;
const LIST_ITEM_RE = /^\s*(?:([-•]|\*(?=\s))|\d+\.)\s+(.*)$/;
const INLINE_RE = new RegExp(
  [
    '`(?<code>[^`\\n]+)`',
    '<(?:@(?<user>[A-Z0-9]+)(?:\\|[^>]*)?|#(?<channel>[A-Z0-9]+)(?:\\|[^>]*)?|!(?<broadcast>here|channel|everyone)|!subteam\\^(?<usergroup>[A-Z0-9]+)(?:\\|[^>]*)?|(?![!@#])(?<url>[^>|\\s]+)(?:\\|(?<label>[^>]*))?)>',
    ':(?<emoji>[a-z][a-z0-9_+-]*):',
    '(?<![A-Za-z0-9])\\*(?=\\S)(?<bold>[^*\\n]*?[^*\\s])\\*(?![A-Za-z0-9])',
    '(?<![A-Za-z0-9])_(?=\\S)(?<italic>[^_\\n]*?[^_\\s])_(?![A-Za-z0-9])',
    '(?<![A-Za-z0-9])~(?=\\S)(?<strike>[^~\\n]*?[^~\\s])~(?![A-Za-z0-9])',
  ].join('|'),
  'g'
);

interface Style {
  bold?: boolean;
  italic?: boolean;
  strike?: boolean;
  code?: boolean;
}

type Inline = { style?: Style } & (
  | { type: 'text'; text: string }
  | { type: 'link'; url: string; text?: string }
  | { type: 'user'; user_id: string }
  | { type: 'channel'; channel_id: string }
  | { type: 'broadcast'; range: string }
  | { type: 'usergroup'; usergroup_id: string }
  | { type: 'emoji'; name: string }
);

interface RichTextSection {
  type: 'rich_text_section';
  elements: Inline[];
}

type RichTextPart =
  | RichTextSection
  | { type: 'rich_text_quote'; elements: Inline[] }
  | { type: 'rich_text_preformatted'; elements: Inline[] }
  | { type: 'rich_text_list'; style: 'bullet' | 'ordered'; elements: RichTextSection[] };

/** One block of the message body. */
export interface BodyBlock {
  type: 'rich_text';
  elements: RichTextPart[];
}

/** Context block of the footer. */
export interface FooterBlock {
  type: 'context';
  elements: { type: 'mrkdwn'; text: string }[];
}

/**
 * Convert Slack mrkdwn into body blocks.
 * @param message - The message in Slack mrkdwn.
 */
export function bodyBlocks(message: string): BodyBlock[] {
  if (message.trim() === '') {
    return [];
  }
  return [{ type: 'rich_text', elements: parseParts(message) }];
}

/** The grey context block shown under an agent message. */
export function footerBlock(): FooterBlock {
  return { type: 'context', elements: [{ type: 'mrkdwn', text: FOOTER_MRKDWN }] };
}

function parseParts(message: string): RichTextPart[] {
  const lines = message.split('\n');
  const parts: RichTextPart[] = [];
  let index = 0;
  while (index < lines.length) {
    const line = lines[index];
    if (line.startsWith('```')) {
      const close = lines.findIndex((candidate, n) => n > index && candidate.startsWith('```'));
      const end = close === -1 ? lines.length : close;
      parts.push({
        type: 'rich_text_preformatted',
        elements: [textElement(lines.slice(index + 1, end).join('\n'), {})],
      });
      index = end + 1;
    } else if (QUOTE_RE.test(line)) {
      const run = takeRun(lines, index, (candidate) => QUOTE_RE.test(candidate));
      const quoted = run.map((candidate) => candidate.replace(QUOTE_RE, '$1')).join('\n');
      parts.push({ type: 'rich_text_quote', elements: parseInline(quoted) });
      index += run.length;
    } else if (LIST_ITEM_RE.test(line)) {
      const style = listStyle(line);
      const run = takeRun(lines, index, (candidate) => listStyle(candidate) === style);
      parts.push({
        type: 'rich_text_list',
        style: style as 'bullet' | 'ordered',
        elements: run.map((item) => ({
          type: 'rich_text_section',
          elements: parseInline(item.replace(LIST_ITEM_RE, '$2')),
        })),
      });
      index += run.length;
    } else {
      const run = takeRun(lines, index, (candidate) => !startsBlock(candidate));
      const paragraph = run.join('\n').trim();
      if (paragraph !== '') {
        parts.push({ type: 'rich_text_section', elements: parseInline(paragraph) });
      }
      index += run.length;
    }
  }
  return parts;
}

function takeRun(lines: string[], start: number, belongs: (line: string) => boolean): string[] {
  const run: string[] = [];
  for (let n = start; n < lines.length && belongs(lines[n]); n += 1) {
    run.push(lines[n]);
  }
  return run;
}

function startsBlock(line: string): boolean {
  return line.startsWith('```') || QUOTE_RE.test(line) || LIST_ITEM_RE.test(line);
}

function listStyle(line: string): 'bullet' | 'ordered' | undefined {
  const match = LIST_ITEM_RE.exec(line);
  if (!match) {
    return undefined;
  }
  return match[1] ? 'bullet' : 'ordered';
}

function parseInline(text: string, style: Style = {}): Inline[] {
  const elements: Inline[] = [];
  let last = 0;
  for (const match of text.matchAll(INLINE_RE)) {
    elements.push(...plainText(text.slice(last, match.index), style));
    elements.push(...tokenElements(match.groups as Record<string, string | undefined>, style));
    last = match.index + match[0].length;
  }
  elements.push(...plainText(text.slice(last), style));
  return elements;
}

function plainText(text: string, style: Style): Inline[] {
  return text === '' ? [] : [textElement(text, style)];
}

function tokenElements(token: Record<string, string | undefined>, style: Style): Inline[] {
  if (token.code !== undefined) {
    return [textElement(token.code, { ...style, code: true })];
  }
  if (token.user !== undefined) {
    return [styled({ type: 'user', user_id: token.user }, style)];
  }
  if (token.channel !== undefined) {
    return [styled({ type: 'channel', channel_id: token.channel }, style)];
  }
  if (token.broadcast !== undefined) {
    return [styled({ type: 'broadcast', range: token.broadcast }, style)];
  }
  if (token.usergroup !== undefined) {
    return [styled({ type: 'usergroup', usergroup_id: token.usergroup }, style)];
  }
  if (token.url !== undefined) {
    const link = { type: 'link', url: decodeEntities(token.url) } as const;
    return [
      styled(
        token.label === undefined ? link : { ...link, text: decodeEntities(token.label) },
        style
      ),
    ];
  }
  if (token.emoji !== undefined) {
    return [styled({ type: 'emoji', name: token.emoji }, style)];
  }
  if (token.bold !== undefined) {
    return parseInline(token.bold, { ...style, bold: true });
  }
  if (token.italic !== undefined) {
    return parseInline(token.italic, { ...style, italic: true });
  }
  return parseInline(token.strike as string, { ...style, strike: true });
}

function textElement(text: string, style: Style): Inline {
  return styled({ type: 'text', text: decodeEntities(text) }, style);
}

function styled(element: Inline, style: Style): Inline {
  return Object.keys(style).length > 0 ? { ...element, style } : element;
}

function decodeEntities(text: string): string {
  return text.replace(/&(lt|gt|amp);/g, (_, name: string) => ENTITIES[name]);
}
