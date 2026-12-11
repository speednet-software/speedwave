export const SECRET_MARKER = "[ukryto sekret]";

const LEFT = "(?<![A-Za-z0-9_-])";

const PATTERNS = [
  `${LEFT}ghp_[A-Za-z0-9]{20,}`,
  `${LEFT}glpat-[A-Za-z0-9_-]{20,}`,
  `${LEFT}xox[a-z]-[A-Za-z0-9-]{10,}`,
  `${LEFT}AKIA[0-9A-Z]{16}`,
  `${LEFT}sk-[A-Za-z0-9_-]{20,}`,
  `${LEFT}eyJ[A-Za-z0-9_-]{8,}\\.eyJ[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}`,
  "-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\\s\\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
];

const SECRETS = new RegExp(PATTERNS.join("|"), "g");

export function redactSecrets(text: string): string {
  return text.replace(SECRETS, SECRET_MARKER);
}
