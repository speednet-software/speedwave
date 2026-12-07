/** A Slack block or block element as returned by the read APIs; only the fields the flattening reads. */
export interface RawBlockNode {
  type?: string;
  text?: string | { text?: string };
  elements?: RawBlockNode[];
  url?: string;
  user_id?: string;
  channel_id?: string;
  name?: string;
  range?: string;
}

const FLATTENED_BLOCK_TYPES = ['rich_text', 'section', 'context', 'markdown'];

/**
 * One line per rich_text, section, context or markdown block: `<block type>: <text without structure>`.
 * @param blocks - Raw blocks of a message.
 */
export function flattenBlocks(blocks: RawBlockNode[] | undefined): string | undefined {
  const lines = (blocks ?? [])
    .filter((block) => FLATTENED_BLOCK_TYPES.includes(block.type as string))
    .map((block) => `${block.type}: ${blockText(block)}`);
  return lines.length > 0 ? lines.join('\n') : undefined;
}

function blockText(block: RawBlockNode): string {
  switch (block.type) {
    case 'rich_text':
      return elementTexts(block).join('\n');
    case 'context':
      return elementTexts(block).filter(Boolean).join(' ');
    default:
      return plain(block.text);
  }
}

function elementTexts(node: RawBlockNode): string[] {
  return (node.elements ?? []).map(elementText);
}

function elementText(node: RawBlockNode): string {
  switch (node.type) {
    case 'text':
    case 'mrkdwn':
    case 'plain_text':
      return plain(node.text);
    case 'link':
      return plain(node.text) || (node.url as string);
    case 'user':
      return `<@${node.user_id}>`;
    case 'channel':
      return `<#${node.channel_id}>`;
    case 'broadcast':
      return `<!${node.range}>`;
    case 'emoji':
      return `:${node.name}:`;
    case 'rich_text_list':
      return elementTexts(node).join('\n');
    default:
      return elementTexts(node).join('');
  }
}

function plain(text: RawBlockNode['text']): string {
  return typeof text === 'string' ? text : (text?.text ?? '');
}
