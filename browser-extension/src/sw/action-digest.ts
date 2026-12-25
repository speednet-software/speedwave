import { lp, listHeader, lpField, utf8 } from "./bytes.ts";
import { sha256 } from "./crypto.ts";
import { ProtocolError, type ActionArgs, type Bodies } from "./protocol.ts";

const LABEL_ACTION = "speedwave-browser-action-v1";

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
    return [lp("click"), lpField(a.element), lpField(a.button), lpField(String(a.click_count))];
  }
  if ("type" in action) {
    const a = action.type;
    return [lp("type"), lpField(a.element), lpField(a.text), lpField(boolText(a.replace))];
  }
  if ("select" in action) {
    const a = action.select;
    return [lp("select"), lpField(a.element), listHeader(a.values.length), ...a.values.map((v) => lp(v))];
  }
  if ("press_key" in action) {
    return [lp("press_key"), lpField(action.press_key.key), lpField(action.press_key.element)];
  }
  if ("hover" in action) {
    return [lp("hover"), lpField(action.hover.element)];
  }
  if ("wait" in action) {
    const a = action.wait;
    return [lp("wait"), lpField(a.ms === null ? null : String(a.ms)), lpField(a.text), lpField(boolText(a.navigation))];
  }
  if ("dialog_respond" in action) {
    const a = action.dialog_respond;
    return [lp("dialog_respond"), lpField(boolText(a.accept)), lpField(a.prompt_text)];
  }
  if ("upload" in action) {
    const a = action.upload;
    return [
      lp("upload"),
      lpField(a.element),
      listHeader(a.files.length),
      ...a.files.flatMap((f) => [lp(f.path), lp(String(f.bytes))]),
    ];
  }
  if ("navigate" in action) {
    const a = action.navigate;
    return [lp("navigate"), lpField(a.url), lpField(a.link), lpField(a.history)];
  }
  if ("close_tab" in action) {
    return [lp("close_tab")];
  }
  if ("click_point" in action) {
    const a = action.click_point;
    return [
      lp("click_point"),
      listHeader(a.coordinate.length),
      ...a.coordinate.map((axis) => lp(String(axis))),
      lpField(String(a.click_count)),
      listHeader(a.modifiers.length),
      ...a.modifiers.map((m) => lp(m)),
    ];
  }
  if ("type_focus" in action) {
    return [lp("type_focus"), lpField(action.type_focus.text)];
  }
  if ("press_chord" in action) {
    const a = action.press_chord;
    return [lp("press_chord"), lpField(a.key), lpField(String(a.repeat))];
  }
  const unknown: never = action;
  throw new ProtocolError("INTERNAL", `unknown action of type ${typeof unknown}`);
}

function boolText(value: boolean | null): string | null {
  return value === null ? null : String(value);
}
