import { MAX_PAGE_TEXT_CHARS } from "./protocol.ts";
import { SECRET_MARKER } from "./secrets.ts";

export interface Page {
  text: string;
  cursor: number | null;
}

function endOutsideMarker(points: string[], start: number, end: number): number {
  const length = SECRET_MARKER.length;
  for (let at = Math.max(start + 1, end - length + 1); at < end; at++) {
    if (points.slice(at, at + length).join("") === SECRET_MARKER) {
      return at;
    }
  }
  return end;
}

export function pageOf(text: string, cursor: number | null): Page {
  const points = Array.from(text);
  const start = cursor ?? 0;
  if (start >= points.length) {
    return { text: "", cursor: null };
  }
  let end = Math.min(start + MAX_PAGE_TEXT_CHARS, points.length);
  if (end < points.length) {
    end = endOutsideMarker(points, start, end);
  }
  return { text: points.slice(start, end).join(""), cursor: end < points.length ? end : null };
}
