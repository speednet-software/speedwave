import type { SelectOption } from "./action-target.ts";
import { autofillTokens, fieldStep, holdsText, type FormContext, type FormField } from "./classify.ts";
import { DocView } from "./doc-view.ts";
import { fieldKey } from "./elements.ts";
import { resolveHref } from "./links.ts";
import { redactSecrets } from "./secrets.ts";
import { numbers, rare, stringAt } from "./snapshot.ts";
import { field } from "./unknown.ts";

export const FIELD_TAGS = new Set(["INPUT", "TEXTAREA", "SELECT"]);
const NOT_FIELD_INPUTS = new Set(["hidden", "submit", "button", "reset", "image"]);
export const SUBMIT_INPUTS = new Set(["submit", "image"]);
const NAMING_ATTRIBUTES = ["id", "name", "class", "data-testid", "data-test-id", "data-qa"];
const MAX_BUTTON_TEXT = 1_000;
const ADDRESS_AUTOFILL = new Set([
  "street-address",
  "address-line1",
  "address-line2",
  "address-line3",
  "address-level1",
  "address-level2",
  "address-level3",
  "address-level4",
  "postal-code",
  "country",
  "country-name",
]);

export class FieldReader {
  private readonly view: DocView;
  private readonly ids: number[];
  private readonly values: Map<number, number>;
  private readonly checked: Set<number>;
  private readonly selected: Set<number>;
  private readonly strings: string[];
  private readonly passwords: readonly string[];
  private readonly frame: string | null;

  constructor(doc: unknown, strings: string[], view: DocView, passwords: readonly string[], frame: string | null) {
    const nodes = field(doc, "nodes");
    this.view = view;
    this.ids = numbers(field(nodes, "backendNodeId"));
    this.values = new Map([...rare(doc, "inputValue"), ...rare(doc, "textValue")]);
    this.checked = new Set(numbers(field(field(nodes, "inputChecked"), "index")));
    this.selected = new Set(numbers(field(field(nodes, "optionSelected"), "index")));
    this.strings = strings;
    this.passwords = passwords;
    this.frame = frame;
  }

  facts(index: number): Omit<FormField, "value" | "checked" | "visible" | "textEntry"> {
    const tag = this.view.nameOf(index);
    const inputType = tag === "INPUT" ? (this.view.inputType(index) ?? "text") : null;
    const node = this.ids[index] ?? -1;
    return {
      backendNodeId: node,
      name: FIELD_TAGS.has(tag) ? this.view.fieldLabel(index, tag) : "",
      inputType,
      autocomplete: this.view.attribute(index, "autocomplete"),
      attributes: NAMING_ATTRIBUTES.map((name) => this.view.attribute(index, name) ?? "")
        .filter((value) => value !== "")
        .join(" "),
      wasPassword: inputType === "password" || this.passwords.includes(fieldKey(this.frame, node)),
    };
  }

  form(index: number, base: string, documentUrl: string): FormContext {
    const fields = this.view.descendants(index).filter((i) => this.isField(i));
    const submit = this.view.descendants(index).find((i) => this.isSubmit(i));
    return {
      method: (this.view.attribute(index, "method") ?? "get").toLowerCase(),
      actionUrl: resolveHref(this.view.attribute(index, "action") ?? "", base) ?? documentUrl,
      search: this.view.attribute(index, "role")?.toLowerCase() === "search" || fields.some((i) => this.view.inputType(i) === "search"),
      defaultButtonName:
        submit === undefined
          ? null
          : this.view.visibleText(submit, MAX_BUTTON_TEXT) || this.view.fallbackLabel(submit, this.view.nameOf(submit)),
      fields: fields.map((i) => this.field(i)),
    };
  }

  options(index: number): SelectOption[] {
    return this.view
      .descendants(index)
      .filter((i) => this.view.nameOf(i) === "OPTION")
      .map((i) => {
        const label = this.view.optionLabel(i);
        return { label, value: this.view.attribute(i, "value") ?? label, selected: this.selected.has(i) };
      });
  }

  alwaysPainted(index: number): boolean {
    const facts = this.facts(index);
    const value = this.text(this.values.get(index));
    return fieldStep(facts) !== null || autofillTokens(facts).some((token) => ADDRESS_AUTOFILL.has(token)) || redactSecrets(value) !== value;
  }

  private field(index: number): FormField {
    const tag = this.view.nameOf(index);
    const type = this.view.inputType(index);
    const value =
      tag === "SELECT"
        ? this.options(index)
            .filter((o) => o.selected)
            .map((o) => o.value)
            .join("\n")
        : this.text(this.values.get(index));
    const checkable = tag === "INPUT" && (type === "checkbox" || type === "radio");
    return {
      ...this.facts(index),
      value,
      checked: checkable ? this.checked.has(index) : null,
      visible: this.view.showsAnything(index),
      textEntry: holdsText(tag, type),
    };
  }

  private text(stringIndex: number | undefined): string {
    return stringIndex === undefined ? "" : stringAt(this.strings, stringIndex);
  }

  private isField(index: number): boolean {
    const tag = this.view.nameOf(index);
    return FIELD_TAGS.has(tag) && !(tag === "INPUT" && NOT_FIELD_INPUTS.has(this.view.inputType(index) ?? "text"));
  }

  private isSubmit(index: number): boolean {
    const tag = this.view.nameOf(index);
    const type = this.view.inputType(index);
    return (tag === "BUTTON" && (type ?? "submit") === "submit") || (tag === "INPUT" && type !== null && SUBMIT_INPUTS.has(type));
  }
}

export function paintedFields(doc: unknown, strings: string[], frame: string | null, passwords: readonly string[]): (index: number) => boolean {
  checkShape(doc, strings);
  const rendered = new Set(numbers(field(field(doc, "layout"), "nodeIndex")));
  const reader = new FieldReader(doc, strings, new DocView(doc, strings, rendered), passwords, frame);
  return (index) => {
    let painted = true;
    try {
      painted = reader.alwaysPainted(index);
    } catch {
      painted = true;
    }
    return painted;
  };
}

export function passwordInputs(doc: unknown, strings: string[], frame: string | null): string[] {
  const nodes = field(doc, "nodes");
  const ids = numbers(field(nodes, "backendNodeId"));
  const view = new DocView(doc, strings, new Set());
  return ids.flatMap((id, index) => (view.nameOf(index) === "INPUT" && view.inputType(index) === "password" ? [fieldKey(frame, id)] : []));
}

function checkShape(doc: unknown, strings: string[]): void {
  const nodes = field(doc, "nodes");
  const names = field(nodes, "nodeName");
  const count = Array.isArray(names) ? names.length : -1;
  const sameLength = (key: string): boolean => {
    const value = field(nodes, key);
    return Array.isArray(value) && value.length === count;
  };
  const pairs = (key: string): boolean => {
    const data = field(nodes, key);
    const index = field(data, "index");
    const values = field(data, "value");
    return data === undefined || (Array.isArray(index) && Array.isArray(values) && index.length === values.length && numbers(values).every((at) => at >= 0 && at < strings.length));
  };
  if (count < 0 || !sameLength("backendNodeId") || !sameLength("attributes") || !pairs("inputValue") || !pairs("textValue")) {
    throw new Error("unexpected DOMSnapshot shape");
  }
}
