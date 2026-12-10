import { isOrigin } from "./protocol.ts";

export function webOrigin(url: string): string | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return null;
  }
  return isOrigin(parsed.origin) ? parsed.origin : null;
}
