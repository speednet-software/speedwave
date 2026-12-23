import { afterAll } from 'vitest';
import { mkdtempSync, rmSync, writeFileSync } from 'fs';
import { tmpdir } from 'os';
import path from 'path';

const dir = mkdtempSync(path.join(tmpdir(), 'slack-tokens-'));
writeFileSync(path.join(dir, 'message_footer.json'), '{"enabled":false}');
process.env.TOKENS_DIR = dir;

afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});
