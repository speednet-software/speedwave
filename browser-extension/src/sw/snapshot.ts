import { field } from "./unknown.ts";

export interface Snapshot {
  strings: string[];
  documents: unknown[];
}

export function asSnapshot(value: unknown): Snapshot {
  const strings = field(value, "strings");
  const documents = field(value, "documents");
  if (!Array.isArray(strings) || !strings.every((s) => typeof s === "string") || !Array.isArray(documents)) {
    throw new Error("unexpected DOMSnapshot shape");
  }
  return { strings, documents };
}

export function documentUrls(value: unknown): string[] | null {
  try {
    const snapshot = asSnapshot(value);
    return snapshot.documents.map((doc) => stringAt(snapshot.strings, field(doc, "documentURL")));
  } catch {
    return null;
  }
}

export function attributeValue(attributes: unknown, strings: string[], name: string): string | null {
  const pairs = numbers(attributes);
  for (let i = 0; i + 1 < pairs.length; i += 2) {
    if ((strings[pairs[i] ?? -1] ?? "").toLowerCase() === name) {
      return strings[pairs[i + 1] ?? -1] ?? "";
    }
  }
  return null;
}

export function numbers(value: unknown): number[] {
  return Array.isArray(value) && value.every((n) => typeof n === "number") ? value : [];
}

export function stringAt(strings: string[], index: unknown): string {
  return typeof index === "number" ? (strings[index] ?? "") : "";
}
