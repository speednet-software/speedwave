import { CHORDS, type Chord, type Key } from "./protocol.ts";

interface KeyEvent {
  key: string;
  code: string;
  windowsVirtualKeyCode: number;
  modifiers: number;
  text?: string;
}

interface KeyCap {
  key: string;
  code: string;
  keyCode: number;
  text?: string;
}

type LastKey<C extends string> = C extends `${string}+${infer Rest}` ? LastKey<Rest> : C;
type KeyName = Key | LastKey<Chord>;

export const SHIFT_MODIFIER = 8;
const CTRL = 2;
const META = 4;
const MAC = /\bMacintosh\b/;
export const TAB_KEY_CODE = 9;

const KEY_CAPS: Record<KeyName, KeyCap> = {
  Tab: { key: "Tab", code: "Tab", keyCode: TAB_KEY_CODE },
  Enter: { key: "Enter", code: "Enter", keyCode: 13, text: "\r" },
  Home: { key: "Home", code: "Home", keyCode: 36 },
  End: { key: "End", code: "End", keyCode: 35 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", keyCode: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", keyCode: 40 },
  ArrowLeft: { key: "ArrowLeft", code: "ArrowLeft", keyCode: 37 },
  ArrowRight: { key: "ArrowRight", code: "ArrowRight", keyCode: 39 },
  Escape: { key: "Escape", code: "Escape", keyCode: 27 },
  PageUp: { key: "PageUp", code: "PageUp", keyCode: 33 },
  PageDown: { key: "PageDown", code: "PageDown", keyCode: 34 },
  Backspace: { key: "Backspace", code: "Backspace", keyCode: 8 },
  Delete: { key: "Delete", code: "Delete", keyCode: 46 },
  A: { key: "a", code: "KeyA", keyCode: 65 },
  F2: { key: "F2", code: "F2", keyCode: 113 },
  Z: { key: "z", code: "KeyZ", keyCode: 90 },
  Y: { key: "y", code: "KeyY", keyCode: 89 },
  B: { key: "b", code: "KeyB", keyCode: 66 },
  I: { key: "i", code: "KeyI", keyCode: 73 },
  U: { key: "u", code: "KeyU", keyCode: 85 },
  "5": { key: "%", code: "Digit5", keyCode: 53 },
};
const CAPS_BY_NAME: ReadonlyMap<string, KeyCap> = new Map(Object.entries(KEY_CAPS));

export function chordEvent(chord: Chord, mac: boolean): KeyEvent {
  const parts = chord.split("+");
  const cap = CAPS_BY_NAME.get(parts.at(-1) ?? "");
  if (cap === undefined) {
    throw new Error("chord without a key");
  }
  const modifiers = parts.slice(0, -1).reduce((sum, part) => sum | (part === "Shift" ? SHIFT_MODIFIER : mac ? META : CTRL), 0);
  const event: KeyEvent = { key: cap.key, code: cap.code, windowsVirtualKeyCode: cap.keyCode, modifiers };
  return cap.text === undefined ? event : { ...event, text: cap.text };
}

export function keyCap(key: Key): KeyCap {
  return KEY_CAPS[key];
}

export function isChordEvent(params: Record<string, unknown>, mac: boolean): boolean {
  return CHORDS.some((chord) => {
    const event = chordEvent(chord, mac);
    return (
      params["key"] === event.key &&
      params["code"] === event.code &&
      params["windowsVirtualKeyCode"] === event.windowsVirtualKeyCode &&
      (params["modifiers"] ?? 0) === event.modifiers &&
      params["nativeVirtualKeyCode"] === undefined
    );
  });
}

export function onMac(userAgent: string): boolean {
  return MAC.test(userAgent);
}
