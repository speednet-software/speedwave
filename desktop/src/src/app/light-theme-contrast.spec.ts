import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { findSrcRoot } from './testing/src-root';

const STYLES_CSS = readFileSync(join(findSrcRoot(), 'styles.css'), 'utf-8');
const AA_TEXT_RATIO = 4.5;
const TEXT_TOKENS = [
  '--ink',
  '--ink-dim',
  '--ink-mute',
  '--teal',
  '--amber',
  '--green',
  '--violet',
  '--rose',
  '--red',
];
const BACKGROUND_TOKENS = ['--bg', '--bg-1', '--bg-2'];

function lightBlock(): string {
  const start = STYLES_CSS.indexOf(':root:not(.dark) {');
  if (start === -1) throw new Error('styles.css: no :root:not(.dark) block found');
  const end = STYLES_CSS.indexOf('\n}', start);
  if (end === -1) throw new Error('styles.css: :root:not(.dark) block is not closed');
  return STYLES_CSS.slice(start, end);
}

function lightToken(block: string, name: string): string {
  const match = new RegExp(`^\\s*${name}:\\s*(#[0-9a-fA-F]{6})\\s*;`, 'm').exec(block);
  if (!match) throw new Error(`styles.css: ${name} is not a 6-digit hex in :root:not(.dark)`);
  return match[1];
}

function channel(hex: string, offset: number): number {
  const value = parseInt(hex.slice(offset, offset + 2), 16) / 255;
  return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function luminance(hex: string): number {
  const h = hex.replace('#', '');
  return 0.2126 * channel(h, 0) + 0.7152 * channel(h, 2) + 0.0722 * channel(h, 4);
}

function contrast(foreground: string, background: string): number {
  const [light, dark] = [luminance(foreground), luminance(background)].sort((a, b) => b - a);
  return (light + 0.05) / (dark + 0.05);
}

describe('light theme text contrast', () => {
  const block = lightBlock();

  for (const token of TEXT_TOKENS) {
    for (const background of BACKGROUND_TOKENS) {
      it(`${token} on ${background} reaches ${AA_TEXT_RATIO}:1`, () => {
        const foregroundHex = lightToken(block, token);
        const backgroundHex = lightToken(block, background);
        const ratio = contrast(foregroundHex, backgroundHex);
        expect(
          ratio,
          `${token} ${foregroundHex} on ${background} ${backgroundHex} is ${ratio.toFixed(2)}:1`
        ).toBeGreaterThanOrEqual(AA_TEXT_RATIO);
      });
    }
  }
});
