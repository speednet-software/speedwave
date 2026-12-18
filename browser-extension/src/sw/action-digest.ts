import { concatBytes, lp, utf8 } from "./bytes.ts";
import { sha256 } from "./crypto.ts";
import { ProtocolError, type ActionArgs, type Bodies } from "./protocol.ts";

const LABEL_ACTION = "speedwave-browser-action-v1";
const ABSENT = Uint8Array.of(0);
const PRESENT = Uint8Array.of(1);

export async function actionDigest(
  session: string,
  prepare: Bodies["op.prepare"],
  basis: Uint8Array,
): Promise<Uint8Array> {
  return sha256(utf8(LABEL_ACTION), lp(session), lp(prepare.tab), ...actionFields(prepare.action), lp(basis));
}

function actionFields(action: ActionArgs): Uint8Array[] {
  if ("click" in action) {
    const a = action.click;
    return [lp("click"), field(a.element), field(a.button), field(String(a.click_count))];
  }
  if ("type" in action) {
    return [lp("type"), field(action.type.element), field(action.type.text)];
  }
  if ("select" in action) {
    const a = action.select;
    return [lp("select"), field(a.element), count(a.values.length), ...a.values.map((v) => lp(v))];
  }
  if ("press_key" in action) {
    return [lp("press_key"), field(action.press_key.key)];
  }
  if ("hover" in action) {
    return [lp("hover"), field(action.hover.element)];
  }
  if ("wait" in action) {
    const a = action.wait;
    return [lp("wait"), field(a.ms === null ? null : String(a.ms)), field(a.text), field(boolText(a.navigation))];
  }
  if ("dialog_respond" in action) {
    const a = action.dialog_respond;
    return [lp("dialog_respond"), field(boolText(a.accept)), field(a.prompt_text)];
  }
  if ("upload" in action) {
    const a = action.upload;
    return [
      lp("upload"),
      field(a.element),
      count(a.files.length),
      ...a.files.flatMap((f) => [lp(f.path), lp(String(f.bytes))]),
    ];
  }
  if ("navigate" in action) {
    const a = action.navigate;
    return [lp("navigate"), field(a.url), field(a.link), field(a.history)];
  }
  if ("close_tab" in action) {
    return [lp("close_tab")];
  }
  const unknown: never = action;
  throw new ProtocolError("INTERNAL", `unknown action of type ${typeof unknown}`);
}

function field(value: string | null): Uint8Array {
  return value === null ? ABSENT : concatBytes(PRESENT, lp(value));
}

function count(n: number): Uint8Array {
  const length = new Uint8Array(4);
  new DataView(length.buffer).setUint32(0, n, false);
  return concatBytes(PRESENT, length);
}

function boolText(value: boolean | null): string | null {
  return value === null ? null : String(value);
}
