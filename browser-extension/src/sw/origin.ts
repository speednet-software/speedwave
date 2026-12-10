import { ORIGIN_PATTERN } from "./protocol.ts";

export function webOrigin(url: string): string | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  return ORIGIN_PATTERN.test(parsed.origin) ? parsed.origin : null;
}
