import type { Classification } from "./classify.ts";
import type { CdpTarget } from "./debugger.ts";
import { field, stringField } from "./unknown.ts";
import type { FieldLength } from "../shared/types.ts";

export interface SelectOption {
  label: string;
  value: string;
  selected: boolean;
}

export interface ActionTarget {
  session: CdpTarget;
  node: number;
  tag: string;
  inputType: string | null;
  subtree: ReadonlySet<number>;
  frameId: string;
  options: SelectOption[];
}

export interface Gathered {
  classification: Classification;
  topOrigin: string;
  frameOrigin: string;
  destinationOrigin: string | null;
  basis: Uint8Array;
  target: ActionTarget | null;
  destinationUrl: string | null;
  historyEntry: number | null;
  passwords: string[];
  name: string;
  row: string;
  fields: FieldLength[];
}

export function isFocused(axNode: unknown): boolean {
  const properties = field(axNode, "properties");
  return (
    Array.isArray(properties) && properties.some((p) => stringField(p, "name") === "focused" && field(field(p, "value"), "value") === true)
  );
}
