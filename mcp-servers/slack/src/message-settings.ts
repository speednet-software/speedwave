import { readFile } from 'fs/promises';
import path from 'path';
import { tokensDir } from '@speedwave/mcp-shared';

/** Filename of the footer setting JSON. SSOT mirror of Rust `consts::SLACK_MESSAGE_FOOTER_FILE` in `crates/speedwave-runtime/src/consts.rs`. */
export const SLACK_MESSAGE_FOOTER_FILE = 'message_footer.json';

/** Whether the footer is on. */
export async function isMessageFooterEnabled(): Promise<boolean> {
  const raw = await readSetting(SLACK_MESSAGE_FOOTER_FILE);
  try {
    return (JSON.parse(raw) as { enabled?: unknown } | null)?.enabled !== false;
  } catch {
    return true;
  }
}

async function readSetting(file: string): Promise<string> {
  try {
    return await readFile(path.join(tokensDir(), file), 'utf-8');
  } catch {
    return '';
  }
}
