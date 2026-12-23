import { CHORDS, type Chord } from "./protocol.ts";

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
}

const CTRL = 2;
const META = 4;
const SHIFT = 8;
const MAC = /\bMacintosh\b/;
const ENTER_TEXT = "\r";

const KEY_CAPS: Record<string, KeyCap> = {
  Tab: { key: "Tab", code: "Tab", keyCode: 9 },
  Enter: { key: "Enter", code: "Enter", keyCode: 13 },
  Home: { key: "Home", code: "Home", keyCode: 36 },
  End: { key: "End", code: "End", keyCode: 35 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", keyCode: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", keyCode: 40 },
  ArrowLeft: { key: "ArrowLeft", code: "ArrowLeft", keyCode: 37 },
  ArrowRight: { key: "ArrowRight", code: "ArrowRight", keyCode: 39 },
  A: { key: "a", code: "KeyA", keyCode: 65 },
  F2: { key: "F2", code: "F2", keyCode: 113 },
  Z: { key: "z", code: "KeyZ", keyCode: 90 },
  Y: { key: "y", code: "KeyY", keyCode: 89 },
  B: { key: "b", code: "KeyB", keyCode: 66 },
  I: { key: "i", code: "KeyI", keyCode: 73 },
  U: { key: "u", code: "KeyU", keyCode: 85 },
  "5": { key: "%", code: "Digit5", keyCode: 53 },
};

export function chordEvent(chord: Chord, mac: boolean): KeyEvent {
  const parts = chord.split("+");
  const cap = KEY_CAPS[parts.at(-1) ?? ""];
  if (cap === undefined) {
    throw new Error("chord without a key");
  }
  const modifiers = parts.slice(0, -1).reduce((sum, part) => sum | (part === "Shift" ? SHIFT : mac ? META : CTRL), 0);
  const event: KeyEvent = { key: cap.key, code: cap.code, windowsVirtualKeyCode: cap.keyCode, modifiers };
  return cap.key === "Enter" ? { ...event, text: ENTER_TEXT } : event;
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
