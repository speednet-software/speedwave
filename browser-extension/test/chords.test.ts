import assert from "node:assert/strict";
import { test } from "node:test";
import { chordEvent, onMac } from "../src/sw/chords.ts";
import { CHORDS } from "../src/sw/protocol.ts";

test("a chord maps to one key with its modifiers, Ctrl as Command on a Mac", () => {
  assert.deepEqual(chordEvent("Ctrl+B", false), { key: "b", code: "KeyB", windowsVirtualKeyCode: 66, modifiers: 2 });
  assert.deepEqual(chordEvent("Ctrl+B", true), { key: "b", code: "KeyB", windowsVirtualKeyCode: 66, modifiers: 4 });
  assert.deepEqual(chordEvent("Ctrl+Shift+ArrowLeft", false), { key: "ArrowLeft", code: "ArrowLeft", windowsVirtualKeyCode: 37, modifiers: 10 });
  assert.deepEqual(chordEvent("Ctrl+Shift+ArrowLeft", true), { key: "ArrowLeft", code: "ArrowLeft", windowsVirtualKeyCode: 37, modifiers: 12 });
  assert.deepEqual(chordEvent("Ctrl+Shift+5", false), { key: "%", code: "Digit5", windowsVirtualKeyCode: 53, modifiers: 10 });
  assert.deepEqual(chordEvent("Shift+Enter", true), { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, modifiers: 8, text: "\r" });
  assert.deepEqual(chordEvent("Shift+Tab", true), { key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, modifiers: 8 });
  assert.deepEqual(chordEvent("Tab", false), { key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, modifiers: 0 });
  assert.deepEqual(chordEvent("F2", true), { key: "F2", code: "F2", windowsVirtualKeyCode: 113, modifiers: 0 });
  assert.deepEqual(chordEvent("Ctrl+Home", false), { key: "Home", code: "Home", windowsVirtualKeyCode: 36, modifiers: 2 });
});

test("every chord of the list has a key and never Alt", () => {
  for (const chord of CHORDS) {
    for (const mac of [false, true]) {
      const event = chordEvent(chord, mac);
      assert.ok(event.key !== "" && event.windowsVirtualKeyCode > 0, chord);
      assert.equal(event.modifiers & 1, 0, chord);
    }
  }
});

test("a Mac is told by the user agent", () => {
  assert.equal(onMac("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/160.0.0.0 Safari/537.36"), true);
  assert.equal(onMac("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/160.0.0.0 Safari/537.36"), false);
  assert.equal(onMac("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/160.0.0.0 Safari/537.36"), false);
});
