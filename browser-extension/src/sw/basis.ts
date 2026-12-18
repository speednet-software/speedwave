import { concatBytes, lp, lpCount, lpField, utf8 } from "./bytes.ts";
import { fieldStep, type Classification, type FormContext, type FormField, type TargetNode } from "./classify.ts";
import { sha256 } from "./crypto.ts";

const LABEL_BASIS = "speedwave-browser-basis-v1";
const ABSENT = Uint8Array.of(0);
const PRESENT = Uint8Array.of(1);
const LENGTH_ONLY = Uint8Array.of(2);

export interface BasisInput {
  classification: Classification;
  topOrigin: string;
  frameOrigin: string;
  destinationOrigin: string | null;
  target: TargetNode | null;
  form: FormContext | null;
}

export function basisDigest(input: BasisInput): Promise<Uint8Array> {
  return sha256(
    utf8(LABEL_BASIS),
    lp(input.classification.kind),
    lpField(input.classification.userStep),
    lp(input.topOrigin),
    lp(input.frameOrigin),
    lpField(input.destinationOrigin),
    targetBytes(input.target),
    formBytes(input.form),
  );
}

function targetBytes(target: TargetNode | null): Uint8Array {
  if (target === null) {
    return ABSENT;
  }
  return concatBytes(
    PRESENT,
    lp(String(target.backendNodeId)),
    lp(target.role),
    lp(target.name),
    lp(target.tag),
    lpField(target.inputType),
  );
}

function formBytes(form: FormContext | null): Uint8Array {
  if (form === null) {
    return ABSENT;
  }
  const action = form.actionUrl === null ? null : parsed(form.actionUrl);
  return concatBytes(
    PRESENT,
    lp(form.method.toLowerCase()),
    lpField(action === null ? null : action.origin),
    lpField(action === null ? null : action.pathname),
    lpCount(form.fields.length),
    ...form.fields.map(fieldBytes),
  );
}

function parsed(url: string): URL | null {
  try {
    return new URL(url);
  } catch {
    return null;
  }
}

function fieldBytes(field: FormField): Uint8Array {
  const value =
    fieldStep(field) === null ? concatBytes(PRESENT, lp(field.value)) : concatBytes(LENGTH_ONLY, u32([...field.value].length));
  return concatBytes(lp(String(field.backendNodeId)), value, lpField(field.checked === null ? null : String(field.checked)));
}

function u32(n: number): Uint8Array {
  const out = new Uint8Array(4);
  new DataView(out.buffer).setUint32(0, n, false);
  return out;
}
