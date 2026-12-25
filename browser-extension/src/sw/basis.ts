import { ABSENT, concatBytes, listHeader, lp, lpField, PRESENT, u32, utf8 } from "./bytes.ts";
import { fieldStep, holdsCardNumber, type Classification, type FormContext, type FormField, type TargetNode } from "./classify.ts";
import { sha256 } from "./crypto.ts";
import { parseUrl } from "./origin.ts";
import type { Metrics } from "./screen-frame.ts";
import { charCount } from "../shared/chars.ts";

const LABEL_BASIS = "speedwave-browser-basis-v1";
const LENGTH_ONLY = Uint8Array.of(2);
const LABEL_POINT = "screen-point";

interface PointBasis {
  x: number;
  y: number;
  metrics: Metrics;
}

interface BasisInput {
  classification: Classification;
  topOrigin: string;
  frameOrigin: string;
  destinationOrigin: string | null;
  target: TargetNode | null;
  form: FormContext | null;
  point: PointBasis | null;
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
    ...(input.point === null ? [] : [pointBytes(input.point)]),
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
    lp(target.text),
    lp(target.tag),
    lpField(target.inputType),
  );
}

function formBytes(form: FormContext | null): Uint8Array {
  if (form === null) {
    return ABSENT;
  }
  const action = form.actionUrl === null ? null : parseUrl(form.actionUrl);
  return concatBytes(
    PRESENT,
    lp(form.method.toLowerCase()),
    lpField(action === null ? null : action.origin),
    lpField(action === null ? null : action.pathname),
    listHeader(form.fields.length),
    ...form.fields.map(fieldBytes),
  );
}

function fieldBytes(field: FormField): Uint8Array {
  const secret = fieldStep(field) !== null || holdsCardNumber(field.value);
  const value = secret ? concatBytes(LENGTH_ONLY, u32(charCount(field.value))) : concatBytes(PRESENT, lp(field.value));
  return concatBytes(lp(String(field.backendNodeId)), value, lpField(field.checked === null ? null : String(field.checked)));
}

function pointBytes({ x, y, metrics }: PointBasis): Uint8Array {
  const { pageX, pageY, layoutX, layoutY, clientWidth, clientHeight, zoom, scale, pixelRatio } = metrics;
  return concatBytes(
    lp(LABEL_POINT),
    ...[x, y, pageX, pageY, layoutX, layoutY, clientWidth, clientHeight].map((n) => lp(String(n))),
    lpField(zoom === null ? null : String(zoom)),
    lp(String(scale)),
    lp(String(pixelRatio)),
  );
}
