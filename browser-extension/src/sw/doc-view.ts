import type { ControlState } from "./protocol.ts";
import { attributeValue, numbers, rare } from "./snapshot.ts";
import { field } from "./unknown.ts";

export const TEXT_NODE = 3;
export const SPACE = " \\t\\r\\n\\f";
export const SPACES = new RegExp(`[${SPACE}]+`, "g");
const INTERACTIVE_ELEMENTS = new Set(["BUTTON", "SUMMARY"]);
const INTERACTIVE_ROLES = new Set([
  "button",
  "link",
  "checkbox",
  "radio",
  "tab",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "switch",
  "textbox",
  "searchbox",
  "combobox",
  "listbox",
  "slider",
  "spinbutton",
  "treeitem",
  "gridcell",
]);
const EDITABLE = new Set(["", "true", "plaintext-only"]);
const LABELABLE = new Set(["INPUT", "SELECT", "TEXTAREA", "BUTTON", "METER", "OUTPUT", "PROGRESS"]);
const INTERACTIVE_CONTENT = new Set(["A", "BUTTON", "INPUT", "SELECT", "TEXTAREA", "DETAILS", "IFRAME", "EMBED", "LABEL"]);
const MAX_LABEL_CHARS = 200;
const MAX_LISTED_OPTIONS = 50;
const MAX_OPTION_LABEL_CHARS = 100;
const CHECKED_STATES = new Map<string, ControlState>([
  ["true", "checked"],
  ["false", "unchecked"],
  ["mixed", "mixed"],
]);
const EXPANDED_STATES = new Map<string, ControlState>([
  ["true", "expanded"],
  ["false", "collapsed"],
]);

export class DocView {
  private readonly strings: string[];
  private readonly rendered: ReadonlySet<number>;
  private readonly names: number[];
  private readonly types: number[];
  private readonly values: number[];
  private readonly parents: number[];
  private readonly attributes: unknown;
  private readonly shadowed: ReadonlySet<number>;
  private readonly checked: ReadonlySet<number>;
  private readonly selected: ReadonlySet<number>;
  private children: number[][] | null = null;
  private ids: Map<string, number> | null = null;
  private labels: Map<string, number> | null = null;

  constructor(doc: unknown, strings: string[], rendered: ReadonlySet<number>) {
    const nodes = field(doc, "nodes");
    this.strings = strings;
    this.rendered = rendered;
    this.names = numbers(field(nodes, "nodeName"));
    this.types = numbers(field(nodes, "nodeType"));
    this.values = numbers(field(nodes, "nodeValue"));
    this.parents = numbers(field(nodes, "parentIndex"));
    this.attributes = field(nodes, "attributes");
    this.shadowed = new Set(rare(doc, "shadowRootType").keys());
    this.checked = new Set(numbers(field(field(nodes, "inputChecked"), "index")));
    this.selected = new Set(numbers(field(field(nodes, "optionSelected"), "index")));
  }

  attribute(index: number, name: string): string | null {
    return attributeValue(Array.isArray(this.attributes) ? this.attributes[index] : undefined, this.strings, name);
  }

  inputType(index: number): string | null {
    return this.attribute(index, "type")?.toLowerCase() ?? null;
  }

  interactive(index: number, name: string): boolean {
    const role = this.attribute(index, "role")?.toLowerCase() ?? "";
    const editable = this.attribute(index, "contenteditable");
    return (
      INTERACTIVE_ELEMENTS.has(name) ||
      INTERACTIVE_ROLES.has(role) ||
      (editable !== null && EDITABLE.has(editable.toLowerCase())) ||
      this.attribute(index, "onclick") !== null
    );
  }

  fallbackLabel(index: number, name: string): string {
    return this.firstOf(index, ["aria-label", "title", "value", "alt"]) ?? this.attribute(index, "role") ?? name.toLowerCase();
  }

  linkName(index: number): string {
    return (
      (this.labelledBy(index) || null) ??
      this.firstOf(index, ["aria-label"]) ??
      this.imageAlt(index) ??
      this.svgTitle(index) ??
      this.firstOf(index, ["title", "value", "alt"]) ??
      this.attribute(index, "role") ??
      ""
    );
  }

  showsAnything(index: number): boolean {
    return this.rendered.has(index) || this.descendants(index).some((i) => this.rendered.has(i));
  }

  fieldLabel(index: number, name: string): string {
    const id = this.attribute(index, "id");
    const forId = id === null ? undefined : this.inTree(this.labelIndex(), index, id);
    return (
      (this.labelledBy(index) || null) ??
      this.firstOf(index, ["aria-label"]) ??
      (this.short(this.textOf(forId)) || null) ??
      (this.short(this.textOf(this.enclosingLabel(index))) || null) ??
      this.firstOf(index, ["placeholder", "title", "name"]) ??
      this.inputType(index) ??
      name.toLowerCase()
    );
  }

  optionList(index: number): string {
    const options = this.descendants(index).filter((i) => this.nameOf(i) === "OPTION");
    const label = (i: number): string => this.short(this.allText(i)).slice(0, MAX_OPTION_LABEL_CHARS);
    const labels = options.map(label).filter((text) => text !== "");
    if (labels.length === 0) {
      return "";
    }
    const listed = labels.slice(0, MAX_LISTED_OPTIONS).join(" | ");
    const chosen = options
      .filter((i) => this.selected.has(i))
      .map(label)
      .filter((text) => text !== "")
      .slice(0, MAX_LISTED_OPTIONS);
    const selected = chosen.length === 0 ? "" : `; selected: ${chosen.join(" | ")}`;
    return ` (options: ${listed}${labels.length > MAX_LISTED_OPTIONS ? " | ..." : ""}${selected})`;
  }

  controlStates(index: number): ControlState[] {
    const name = this.nameOf(index);
    const type = this.inputType(index);
    const native = name === "INPUT" && (type === "checkbox" || type === "radio");
    const checked = native
      ? this.checked.has(index)
        ? "checked"
        : "unchecked"
      : CHECKED_STATES.get(this.attribute(index, "aria-checked")?.trim().toLowerCase() ?? "");
    const parent = this.parents[index] ?? -1;
    const expanded =
      name === "SUMMARY" && parent >= 0 && this.nameOf(parent) === "DETAILS"
        ? this.attribute(parent, "open") === null
          ? "collapsed"
          : "expanded"
        : EXPANDED_STATES.get(this.attribute(index, "aria-expanded")?.trim().toLowerCase() ?? "");
    return [checked, expanded].filter((state) => state !== undefined);
  }

  labelArea(index: number): number[] {
    return this.labelsOf(index).flatMap((label) => [
      label,
      ...this.descendants(label).filter((node) => !this.withinInteractive(node, label)),
    ]);
  }

  nameOf(index: number): string {
    return (this.strings[this.names[index] ?? -1] ?? "").toUpperCase();
  }

  descendants(index: number): number[] {
    const children = this.childLists();
    const out: number[] = [];
    const stack = [...(children[index] ?? [])].reverse();
    for (let next = stack.pop(); next !== undefined; next = stack.pop()) {
      out.push(next);
      stack.push(...[...(children[next] ?? [])].reverse());
    }
    return out;
  }

  visibleText(index: number, max: number): string {
    return this.textOf(index).replace(SPACES, " ").trim().slice(0, max);
  }

  optionLabel(index: number): string {
    return this.short(this.allText(index));
  }

  editable(index: number): boolean {
    const own = this.attribute(index, "contenteditable");
    const holder = own === null ? this.ancestor(index, (at) => this.attribute(at, "contenteditable") !== null) : index;
    const value = holder === null ? null : this.attribute(holder, "contenteditable");
    return value !== null && EDITABLE.has(value.toLowerCase());
  }

  ancestor(index: number, matches: (at: number) => boolean): number | null {
    for (let at = this.parents[index] ?? -1; at >= 0; at = this.parents[at] ?? -1) {
      if (matches(at)) {
        return at;
      }
    }
    return null;
  }

  private labelledBy(index: number): string {
    const labelledBy = this.attribute(index, "aria-labelledby");
    return labelledBy === null
      ? ""
      : this.short(
          labelledBy
            .split(/\s+/)
            .map((id) => this.textOf(this.inTree(this.idIndex(), index, id)))
            .join(" "),
        );
  }

  private imageAlt(index: number): string | null {
    for (const image of this.descendants(index)) {
      const alt = this.nameOf(image) === "IMG" && this.rendered.has(image) ? this.firstOf(image, ["alt"]) : null;
      if (alt !== null) {
        return alt;
      }
    }
    return null;
  }

  private svgTitle(index: number): string | null {
    const own = this.childLists()[index]?.find((i) => this.nameOf(i) === "TITLE");
    const ownText = own === undefined ? "" : this.short(this.allText(own));
    if (ownText !== "") {
      return ownText;
    }
    for (const svg of this.descendants(index)) {
      const title =
        this.nameOf(svg) === "SVG" && this.rendered.has(svg) ? this.descendants(svg).find((i) => this.nameOf(i) === "TITLE") : undefined;
      const text = title === undefined ? "" : this.short(this.allText(title));
      if (text !== "") {
        return text;
      }
    }
    return null;
  }

  private firstOf(index: number, names: readonly string[]): string | null {
    for (const name of names) {
      const value = this.short(this.attribute(index, name) ?? "");
      if (value !== "") {
        return value;
      }
    }
    return null;
  }

  private short(text: string): string {
    return text.replace(SPACES, " ").trim().slice(0, MAX_LABEL_CHARS);
  }

  private textOf(index: number | undefined): string {
    if (index === undefined) {
      return "";
    }
    return this.descendants(index)
      .filter((i) => this.types[i] === TEXT_NODE && this.rendered.has(i))
      .map((i) => this.strings[this.values[i] ?? -1] ?? "")
      .join(" ");
  }

  private allText(index: number): string {
    return this.descendants(index)
      .filter((i) => this.types[i] === TEXT_NODE)
      .map((i) => this.strings[this.values[i] ?? -1] ?? "")
      .join(" ");
  }

  private labelsOf(index: number): number[] {
    if (!this.labelable(index)) {
      return [];
    }
    return this.names.flatMap((_, at) => (this.nameOf(at) === "LABEL" && this.controlOf(at) === index ? [at] : []));
  }

  private controlOf(label: number): number | undefined {
    const named = this.attribute(label, "for");
    if (named !== null) {
      return this.inTree(this.idIndex(), label, named);
    }
    const tree = this.treeOf(label);
    return this.descendants(label).find((node) => this.labelable(node) && this.treeOf(node) === tree);
  }

  private labelable(index: number): boolean {
    const name = this.nameOf(index);
    return LABELABLE.has(name) && !(name === "INPUT" && this.inputType(index) === "hidden");
  }

  private withinInteractive(node: number, label: number): boolean {
    for (let at = node; at >= 0 && at !== label; at = this.parents[at] ?? -1) {
      const name = this.nameOf(at);
      if (INTERACTIVE_CONTENT.has(name) || this.interactive(at, name)) {
        return true;
      }
    }
    return false;
  }

  private enclosingLabel(index: number): number | undefined {
    return this.ancestor(index, (at) => this.nameOf(at) === "LABEL") ?? undefined;
  }

  private childLists(): number[][] {
    if (this.children === null) {
      const lists: number[][] = this.parents.map(() => []);
      this.parents.forEach((parent, i) => lists[parent]?.push(i));
      this.children = lists;
    }
    return this.children;
  }

  private inTree(index: Map<string, number>, at: number, value: string): number | undefined {
    return index.get(`${this.treeOf(at)} ${value}`);
  }

  private idIndex(): Map<string, number> {
    this.ids ??= this.indexBy("id", () => true);
    return this.ids;
  }

  private labelIndex(): Map<string, number> {
    this.labels ??= this.indexBy("for", (i) => this.nameOf(i) === "LABEL");
    return this.labels;
  }

  private indexBy(attribute: string, keep: (index: number) => boolean): Map<string, number> {
    const found = new Map<string, number>();
    this.names.forEach((_, i) => {
      const value = this.attribute(i, attribute);
      const key = `${this.treeOf(i)} ${value}`;
      if (value !== null && keep(i) && !found.has(key)) {
        found.set(key, i);
      }
    });
    return found;
  }

  private treeOf(index: number): number {
    return this.shadowed.has(index) ? (this.ancestor(index, (at) => !this.shadowed.has(at)) ?? -1) : -1;
  }
}
