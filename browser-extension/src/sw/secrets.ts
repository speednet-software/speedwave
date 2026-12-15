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
  "-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\\s\\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
];

const SECRET_AT = new RegExp(PATTERNS.join("|"), "y");
const PREFIXES = /ghp_|glpat-|xox[a-z]-|AKIA|sk-|eyJ|-----BEGIN /g;
const PEM_PREFIX = "-----BEGIN ";
const JWT_PREFIX = "eyJ";
const TOKEN_RUN = /[A-Za-z0-9_-]*/y;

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
  let jwtFailedUntil = 0;
  PREFIXES.lastIndex = 0;
  for (let prefix = PREFIXES.exec(text); prefix !== null; prefix = PREFIXES.exec(text)) {
    const at = prefix.index;
    const jwt = prefix[0] === JWT_PREFIX;
    PREFIXES.lastIndex = at + 1;
    if ((prefix[0] !== PEM_PREFIX && !bounded(at)) || (jwt && at < jwtFailedUntil)) {
      continue;
    }
    SECRET_AT.lastIndex = at;
    const match = SECRET_AT.exec(text);
    if (match === null) {
      if (jwt) {
        TOKEN_RUN.lastIndex = at;
        TOKEN_RUN.exec(text);
        jwtFailedUntil = TOKEN_RUN.lastIndex;
      }
      continue;
    }
    out.push(text.slice(copied, at), SECRET_MARKER);
    copied = at + match[0].length;
    PREFIXES.lastIndex = copied;
  }
  out.push(text.slice(copied));
  return out.join("");
}
