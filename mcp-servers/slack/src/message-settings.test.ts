import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { mkdtemp, rm, writeFile, mkdir } from 'fs/promises';
import { tmpdir } from 'os';
import path from 'path';
import {
  SLACK_MESSAGE_FOOTER_FILE,
  isMessageFooterEnabled,
  readBodyVariant,
} from './message-settings.js';

describe('message settings', () => {
  let dir: string;
  let previous: string | undefined;

  beforeEach(async () => {
    previous = process.env.TOKENS_DIR;
    dir = await mkdtemp(path.join(tmpdir(), 'slack-message-settings-'));
    process.env.TOKENS_DIR = dir;
  });

  afterEach(async () => {
    process.env.TOKENS_DIR = previous;
    if (previous === undefined) {
      delete process.env.TOKENS_DIR;
    }
    await rm(dir, { recursive: true, force: true });
  });

  describe('isMessageFooterEnabled', () => {
    it('is on when the file is absent', async () => {
      expect(await isMessageFooterEnabled()).toBe(true);
    });

    it('follows enabled true and false', async () => {
      await writeFile(path.join(dir, SLACK_MESSAGE_FOOTER_FILE), '{"enabled":false}');
      expect(await isMessageFooterEnabled()).toBe(false);
      await writeFile(path.join(dir, SLACK_MESSAGE_FOOTER_FILE), '{"enabled":true}');
      expect(await isMessageFooterEnabled()).toBe(true);
    });

    it.each([
      ['not JSON', '{nope'],
      ['JSON null', 'null'],
      ['no enabled key', '{}'],
      ['enabled a string', '{"enabled":"false"}'],
      ['enabled a number', '{"enabled":0}'],
    ])('is on when the file is %s', async (_name, body) => {
      await writeFile(path.join(dir, SLACK_MESSAGE_FOOTER_FILE), body);
      expect(await isMessageFooterEnabled()).toBe(true);
    });

    it('is on when the file cannot be read', async () => {
      await mkdir(path.join(dir, SLACK_MESSAGE_FOOTER_FILE));
      expect(await isMessageFooterEnabled()).toBe(true);
    });
  });

  describe('readBodyVariant', () => {
    it('is rich_text when the file is absent', async () => {
      expect(await readBodyVariant()).toBe('rich_text');
    });

    it.each(['rich_text', 'section', 'markdown'] as const)('reads %s', async (variant) => {
      await writeFile(path.join(dir, 'body_variant'), `${variant}\n`);
      expect(await readBodyVariant()).toBe(variant);
    });

    it('is rich_text for an unknown value', async () => {
      await writeFile(path.join(dir, 'body_variant'), 'blocks');
      expect(await readBodyVariant()).toBe('rich_text');
    });

    it('is rich_text when the file cannot be read', async () => {
      await mkdir(path.join(dir, 'body_variant'));
      expect(await readBodyVariant()).toBe('rich_text');
    });
  });
});
