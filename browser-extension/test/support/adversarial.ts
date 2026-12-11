export const ADVERSARIAL_BUDGET_MS = 500;

const SIZE = 512 * 1024;

function fill(unit: string): string {
  return unit.repeat(Math.ceil(SIZE / unit.length)).slice(0, SIZE);
}

export const ADVERSARIAL_TEXTS: [string, string][] = [
  ["ask-", fill("ask-")],
  ["axoxb-", fill("axoxb-")],
  ["aglpat-", fill("aglpat-")],
  ["-eyJ", fill("-eyJ")],
  ["mixed", fill("ask-axoxb-aglpat-eyJ-xghp_AKIA")],
];

export function elapsedMs(run: () => void): number {
  const start = performance.now();
  run();
  return performance.now() - start;
}
