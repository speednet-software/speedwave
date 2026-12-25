import { webOrigin } from "./origin.ts";
import { field } from "./unknown.ts";

const INHERITING_URL = /^about:(blank|srcdoc)([?#]|$)/;
const FRAME_OWNERS = new Set(["IFRAME", "FRAME", "OBJECT", "EMBED", "FENCEDFRAME"]);

export interface Snapshot {
  strings: string[];
  documents: unknown[];
}

export interface NodeAt {
  doc: number;
  index: number;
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

export function documentOrigins(snapshot: Snapshot): (string | null)[] {
  const holder = new Map<number, number>();
  snapshot.documents.forEach((doc, index) => {
    for (const content of rare(doc, "contentDocumentIndex").values()) {
      holder.set(content, index);
    }
  });
  const resolved = new Map<number, string | null>();
  const originOf = (index: number, seen: Set<number>): string | null => {
    const known = resolved.get(index);
    if (known !== undefined) {
      return known;
    }
    const url = stringAt(snapshot.strings, field(snapshot.documents[index], "documentURL"));
    let origin: string | null;
    if (INHERITING_URL.test(url)) {
      const parent = holder.get(index);
      origin = parent === undefined || seen.has(parent) ? null : originOf(parent, seen.add(index));
    } else {
      origin = webOrigin(url);
    }
    resolved.set(index, origin);
    return origin;
  };
  return snapshot.documents.map((_, index) => originOf(index, new Set()));
}

export function ownOrigin(snapshot: Snapshot, doc: number): string | null {
  return webOrigin(stringAt(snapshot.strings, field(snapshot.documents[doc], "documentURL")));
}

export function findNode(snapshot: Snapshot, node: number): NodeAt | null {
  const doc = snapshot.documents.findIndex((d) => backendIds(d).includes(node));
  return doc === -1 ? null : { doc, index: backendIds(snapshot.documents[doc]).indexOf(node) };
}

export function ownsFrame(snapshot: Snapshot, at: NodeAt): boolean {
  const names = numbers(field(field(snapshot.documents[at.doc], "nodes"), "nodeName"));
  return FRAME_OWNERS.has(stringAt(snapshot.strings, names[at.index]).toUpperCase());
}

export function frameOwnerIds(snapshot: Snapshot): number[] {
  return snapshot.documents.flatMap((doc) => {
    const names = numbers(field(field(doc, "nodes"), "nodeName"));
    const ids = backendIds(doc);
    return names.flatMap((name, index) => (FRAME_OWNERS.has(stringAt(snapshot.strings, name).toUpperCase()) ? [ids[index] ?? -1] : []));
  });
}

export function rare(doc: unknown, key: string): Map<number, number> {
  const data = field(field(doc, "nodes"), key);
  const index = numbers(field(data, "index"));
  const value = numbers(field(data, "value"));
  return new Map(index.map((node, i) => [node, value[i] ?? -1]));
}

function backendIds(doc: unknown): number[] {
  return numbers(field(field(doc, "nodes"), "backendNodeId"));
}
