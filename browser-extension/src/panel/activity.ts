import { el, originLine } from "./components.ts";
import { icon, type IconName } from "./icons.ts";
import { outcomeText, outcomeTone, type OutcomeTone } from "./view.ts";
import type { HistoryEntry } from "../shared/types.ts";

export interface NowRow {
  text: string;
  origin: string;
  waiting: boolean;
}

export interface ActivityView {
  entries: readonly HistoryEntry[];
  now: NowRow | null;
}

export interface Activity {
  node: HTMLElement;
  show(view: ActivityView): void;
}

interface Row {
  entry: HistoryEntry;
  node: HTMLElement;
}

const LATEST = 5;
const FRESH_MS = 1_500;

const TONE_ICON: Record<OutcomeTone, IconName> = {
  ok: "check",
  no: "x",
  you: "hand",
  wait: "clock",
  fail: "warn",
};

export function activity(later: (run: () => void, ms: number) => void): Activity {
  const node = el("section", undefined, "sect activity");
  const count = el("span", "0", "count");
  const toggle = el("button", "Hide", "link");
  toggle.type = "button";
  toggle.setAttribute("aria-expanded", "true");
  const heading = el("h2");
  heading.append(el("span", "Activity"), count, toggle);
  const body = el("div", undefined, "act-body");
  const now = el("div", undefined, "now-row");
  now.setAttribute("aria-live", "polite");
  now.hidden = true;
  const list = el("ol", undefined, "act-list");
  const empty = el("p", "The agent's steps appear here.", "act-empty small muted");
  const more = el("button", "", "btn ghost more");
  more.type = "button";
  more.hidden = true;
  body.append(now, list, empty, more);
  node.append(heading, body);

  let rows: Row[] = [];
  let shownNow = "";
  let expanded = false;

  const layout = (): void => {
    const total = rows.length;
    rows.forEach((row, i) => {
      row.node.hidden = !expanded && total - 1 - i >= LATEST;
    });
    more.hidden = total <= LATEST;
    more.textContent = expanded ? `Show the latest ${LATEST}` : `Show all ${total} steps`;
    count.textContent = String(total);
    empty.hidden = total > 0 || !now.hidden;
  };

  const highlight = (row: HTMLElement): void => {
    row.classList.add("fresh");
    later(() => row.classList.remove("fresh"), FRESH_MS);
  };

  toggle.addEventListener("click", () => {
    body.hidden = !body.hidden;
    toggle.textContent = body.hidden ? "Show" : "Hide";
    toggle.setAttribute("aria-expanded", String(!body.hidden));
  });
  more.addEventListener("click", () => {
    expanded = !expanded;
    layout();
  });

  const show = (view: ActivityView): void => {
    const nowKey = view.now === null ? "" : JSON.stringify(view.now);
    if (nowKey !== shownNow) {
      shownNow = nowKey;
      now.hidden = view.now === null;
      now.replaceChildren(...(view.now === null ? [] : nowParts(view.now)));
    }
    rows = update(rows, view.entries, list, highlight);
    layout();
  };

  return { node, show };
}

function nowParts(row: NowRow): (HTMLElement | string)[] {
  const what = el("span", undefined, "what");
  what.append(el("span", row.waiting ? "Waiting for your approval" : "Now", "now-label"), " ", row.text);
  what.title = row.text;
  const parts: HTMLElement[] = [toneIcon(row.waiting ? "wait" : "ok", row.waiting ? "clock" : "dot"), what];
  if (row.origin !== "") {
    const where = el("span", undefined, "where");
    where.append(originLine(row.origin, "origin host", false));
    parts.push(where);
  }
  return parts;
}

function update(rows: Row[], next: readonly HistoryEntry[], list: HTMLElement, highlight: (row: HTMLElement) => void): Row[] {
  const dropped = continuation(rows, next);
  if (dropped === null) {
    const fresh = next.map((entry) => ({ entry, node: rowNode(entry) }));
    list.replaceChildren(...fresh.map((r) => r.node).reverse());
    return fresh;
  }
  for (const row of rows.slice(0, dropped)) {
    row.node.remove();
  }
  const kept = rows.slice(dropped);
  const last = kept.at(-1);
  const lastNext = next[kept.length - 1];
  if (last !== undefined && lastNext !== undefined && !sameEntry(last.entry, lastNext)) {
    last.entry = lastNext;
    fillRow(last.node, lastNext);
    highlight(last.node);
  }
  const added = next.slice(kept.length).map((entry) => ({ entry, node: rowNode(entry) }));
  for (const row of added) {
    list.prepend(row.node);
    highlight(row.node);
  }
  return [...kept, ...added];
}

function continuation(rows: readonly Row[], next: readonly HistoryEntry[]): number | null {
  if (rows.length === 0) {
    return null;
  }
  for (let dropped = 0; dropped < rows.length; dropped++) {
    const kept = rows.slice(dropped);
    if (kept.length > next.length) {
      continue;
    }
    const lastAt = kept.length - 1;
    const matches = kept.every((row, i) => {
      const other = next[i];
      return other !== undefined && (i === lastAt ? sameStep(row.entry, other) : sameEntry(row.entry, other));
    });
    if (matches) {
      return dropped;
    }
  }
  return null;
}

function sameStep(a: HistoryEntry, b: HistoryEntry): boolean {
  return a.session === b.session && a.text === b.text && a.outcome === b.outcome && a.origin === b.origin && a.count <= b.count;
}

function sameEntry(a: HistoryEntry, b: HistoryEntry): boolean {
  return sameStep(a, b) && a.count === b.count && a.at === b.at;
}

function rowNode(entry: HistoryEntry): HTMLElement {
  const node = el("li", undefined, "act-row");
  fillRow(node, entry);
  return node;
}

function fillRow(node: HTMLElement, entry: HistoryEntry): void {
  const text = entry.count > 1 ? `${entry.text} ×${entry.count}` : entry.text;
  const what = el("span", text, "what");
  what.title = text;
  const where = el("span", undefined, "where");
  if (entry.origin !== "") {
    where.append(originLine(entry.origin, "origin host", false));
  }
  if (entry.outcome !== "done") {
    where.append(el("span", outcomeText(entry.outcome), "note"));
  }
  node.replaceChildren(toneIcon(outcomeTone(entry.outcome), null), what, el("span", clockTime(entry.at), "when"), where);
}

function toneIcon(tone: OutcomeTone, name: IconName | null): HTMLElement {
  const holder = el("span", undefined, `ic ${tone}`);
  holder.append(icon(name ?? TONE_ICON[tone]));
  return holder;
}

function clockTime(at: number): string {
  const time = new Date(at);
  return `${String(time.getHours()).padStart(2, "0")}:${String(time.getMinutes()).padStart(2, "0")}`;
}
