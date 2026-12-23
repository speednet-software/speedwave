import type { Classification } from "./classify.ts";
import type { CdpTarget } from "./debugger.ts";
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
  hitArea: ReadonlySet<number>;
  frameId: string;
  frameTarget: string | null;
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
  role: string;
  row: string;
  fields: FieldLength[];
  point: { x: number; y: number } | null;
}
