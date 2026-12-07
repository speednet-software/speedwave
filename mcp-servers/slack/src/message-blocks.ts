/** Block type that carries the message body. */
export type BodyVariant = 'rich_text' | 'section' | 'markdown';

export const FOOTER_PLAIN_TEXT = 'Sent using Speedwave';

const FOOTER_MRKDWN = '*Sent using* Speedwave';
const SECTION_TEXT_LIMIT = 3000;
const ENTITIES: Record<string, string> = { lt: '<', gt: '>', amp: '&' };
const QUOTE_RE = /^>\s?(.*)$/;
const LIST_ITEM_RE = /^\s*(?:([-•]|\*(?=\s))|\d+\.)\s+(.*)$/;
const INLINE_RE = new RegExp(
  [
    '`(?<code>[^`\\n]+)`',
    '<(?:@(?<user>[A-Z0-9]+)(?:\\|[^>]*)?|#(?<channel>[A-Z0-9]+)(?:\\|[^>]*)?|!(?<broadcast>here|channel|everyone)|(?![!@#])(?<url>[^>|\\s]+)(?:\\|(?<label>[^>]*))?)>',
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
export type BodyBlock =
  | { type: 'rich_text'; elements: RichTextPart[] }
  | { type: 'section'; text: { type: 'mrkdwn'; text: string } }
  | { type: 'markdown'; text: string };

/** Context block of the footer. */
export interface FooterBlock {
  type: 'context';
  elements: { type: 'mrkdwn'; text: string }[];
}

/**
 * Convert Slack mrkdwn into the body blocks of one variant; no blocks for a blank message.
 * @param message - The message in Slack mrkdwn.
 * @param variant - Which block type carries the body.
 */
export function bodyBlocks(message: string, variant: BodyVariant): BodyBlock[] {
  if (message.trim() === '') {
    return [];
  }
  if (variant === 'section') {
    return sectionChunks(message).map((text) => ({
      type: 'section',
      text: { type: 'mrkdwn', text },
    }));
  }
  const parts = parseParts(message);
  if (variant === 'markdown') {
    return [{ type: 'markdown', text: parts.map(renderMarkdownPart).join('\n\n') }];
  }
  return [{ type: 'rich_text', elements: parts }];
}

/** The grey context block shown under an agent message. */
export function footerBlock(): FooterBlock {
  return { type: 'context', elements: [{ type: 'mrkdwn', text: FOOTER_MRKDWN }] };
}

function sectionChunks(message: string): string[] {
  const chunks: string[] = [];
  for (const line of message.split('\n').flatMap(cutLine)) {
    const last = chunks.length - 1;
    if (last >= 0 && chunks[last].length + 1 + line.length <= SECTION_TEXT_LIMIT) {
      chunks[last] += `\n${line}`;
    } else {
      chunks.push(line);
    }
  }
  return chunks;
}

function cutLine(line: string): string[] {
  const pieces = Math.max(1, Math.ceil(line.length / SECTION_TEXT_LIMIT));
  return Array.from({ length: pieces }, (_, n) =>
    line.slice(n * SECTION_TEXT_LIMIT, (n + 1) * SECTION_TEXT_LIMIT)
  );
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

function renderMarkdownPart(part: RichTextPart): string {
  switch (part.type) {
    case 'rich_text_section':
      return renderMarkdownInline(part.elements);
    case 'rich_text_quote':
      return renderMarkdownInline(part.elements)
        .split('\n')
        .map((line) => `> ${line}`)
        .join('\n');
    case 'rich_text_preformatted':
      return `\`\`\`\n${renderMarkdownInline(part.elements)}\n\`\`\``;
    case 'rich_text_list':
      return part.elements
        .map(
          (item, n) =>
            `${part.style === 'bullet' ? '-' : `${n + 1}.`} ${renderMarkdownInline(item.elements)}`
        )
        .join('\n');
  }
}

function renderMarkdownInline(elements: Inline[]): string {
  return elements.map(renderMarkdownElement).join('');
}

function renderMarkdownElement(element: Inline): string {
  const style = element.style ?? {};
  let out = markdownBase(element);
  if (style.code) out = `\`${out}\``;
  if (style.italic) out = `_${out}_`;
  if (style.strike) out = `~~${out}~~`;
  if (style.bold) out = `**${out}**`;
  return out;
}

function markdownBase(element: Inline): string {
  switch (element.type) {
    case 'text':
      return element.text;
    case 'link':
      return element.text === undefined ? element.url : `[${element.text}](${element.url})`;
    case 'user':
      return `<@${element.user_id}>`;
    case 'channel':
      return `<#${element.channel_id}>`;
    case 'broadcast':
      return `<!${element.range}>`;
    case 'emoji':
      return `:${element.name}:`;
  }
}
