import { readFile } from 'fs/promises';
import path from 'path';
import { tokensDir } from '@speedwave/mcp-shared';
import type { BodyVariant } from './message-blocks.js';

/** Filename of the footer setting JSON. SSOT mirror of Rust `consts::SLACK_MESSAGE_FOOTER_FILE` in `crates/speedwave-runtime/src/consts.rs`. */
export const SLACK_MESSAGE_FOOTER_FILE = 'message_footer.json';

const BODY_VARIANT_FILE = 'body_variant';

const BODY_VARIANTS: readonly string[] = ['rich_text', 'section', 'markdown'];

/** True unless the footer setting file holds `{"enabled": false}`; a missing, unreadable or malformed file leaves the footer on. */
export async function isMessageFooterEnabled(): Promise<boolean> {
  const raw = await readSetting(SLACK_MESSAGE_FOOTER_FILE);
  try {
    return (JSON.parse(raw) as { enabled?: unknown } | null)?.enabled !== false;
  } catch {
    return true;
  }
}

/** The body block variant named in the `body_variant` file; `rich_text` when the file is missing, unreadable or names no variant. */
export async function readBodyVariant(): Promise<BodyVariant> {
  const raw = (await readSetting(BODY_VARIANT_FILE)).trim();
  return BODY_VARIANTS.includes(raw) ? (raw as BodyVariant) : 'rich_text';
}

async function readSetting(file: string): Promise<string> {
  try {
    return await readFile(path.join(tokensDir(), file), 'utf-8');
  } catch {
    return '';
  }
}
