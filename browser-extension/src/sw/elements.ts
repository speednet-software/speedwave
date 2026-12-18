import type { ElementRef, SessionTab } from "../shared/types.ts";

const MAX_ELEMENT_REFS = 10_000;
const MAX_PASSWORD_FIELDS = 1_000;

export class ElementBook {
  readonly entries: ElementRef[] = [];
  private readonly known = new Map<string, number>();
  private readonly given = new Map<string, number>();
  private nextRef: number;

  constructor(previous: readonly ElementRef[], next: number) {
    for (const entry of previous) {
      this.known.set(fieldKey(entry.frame, entry.node), entry.ref);
    }
    this.nextRef = next;
  }

  get next(): number {
    return this.nextRef;
  }

  refFor(frame: string | null, node: number, link: boolean): number | null {
    const key = fieldKey(frame, node);
    const given = this.given.get(key);
    if (given !== undefined) {
      return given;
    }
    if (this.entries.length >= MAX_ELEMENT_REFS) {
      return null;
    }
    const ref = this.known.get(key) ?? this.nextRef++;
    this.given.set(key, ref);
    this.entries.push({ ref, frame, node, link });
    return ref;
  }
}

export function fieldKey(frame: string | null, node: number): string {
  return `${frame ?? ""}:${node}`;
}

export function elementOf(tab: SessionTab, element: string): ElementRef | null {
  const ref = Number(element.slice(1));
  return tab.elements.find((entry) => entry.ref === ref) ?? null;
}

export function withPasswords(known: readonly string[], found: readonly string[]): string[] {
  return [...new Set([...known, ...found])].slice(-MAX_PASSWORD_FIELDS);
}
