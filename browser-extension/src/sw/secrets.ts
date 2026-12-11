export const SECRET_MARKER = "[ukryto sekret]";
export const ELEMENT_BOUNDARY = "￿";

const WORD = /[A-Za-z0-9_]/;

const PATTERNS = [
  "ghp_[A-Za-z0-9]{20,}",
  "glpat-[A-Za-z0-9_-]{20,}",
  "xox[a-z]-[A-Za-z0-9-]{10,}",
  "AKIA[0-9A-Z]{16}",
  "sk-[A-Za-z0-9_-]{20,}",
  "eyJ[A-Za-z0-9_-]{8,}\\.eyJ[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}",
  "(?<pem>-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\\s\\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$))",
];

const SECRETS = new RegExp(PATTERNS.join("|"), "g");

export function redactSecrets(marked: string): string {
  const pieces = marked.split(ELEMENT_BOUNDARY);
  const text = pieces.join("");
  const boundaries = new Set<number>();
  let offset = 0;
  for (const piece of pieces.slice(0, -1)) {
    offset += piece.length;
    boundaries.add(offset);
  }
  const bounded = (at: number): boolean => at === 0 || boundaries.has(at) || !WORD.test(text[at - 1] ?? "");
  const out: string[] = [];
  let copied = 0;
  SECRETS.lastIndex = 0;
  for (let match = SECRETS.exec(text); match !== null; match = SECRETS.exec(text)) {
    if (match.groups?.["pem"] === undefined && !bounded(match.index)) {
      SECRETS.lastIndex = match.index + 1;
      continue;
    }
    out.push(text.slice(copied, match.index), SECRET_MARKER);
    copied = match.index + match[0].length;
    SECRETS.lastIndex = Math.max(copied, match.index + 1);
  }
  out.push(text.slice(copied));
  return out.join("");
}
