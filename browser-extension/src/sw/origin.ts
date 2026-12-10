export function originOf(url: string): string {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return "";
  }
  if (parsed.origin !== "null") {
    return parsed.origin;
  }
  return `${parsed.protocol}//${parsed.host}`;
}
