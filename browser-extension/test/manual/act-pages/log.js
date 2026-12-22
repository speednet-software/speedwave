"use strict";
(() => {
  const events = [];
  window.speedwaveEvents = events;
  const out = document.createElement("pre");
  out.id = "event-log";
  out.setAttribute("aria-label", "Event log");
  const heading = document.createElement("h2");
  heading.textContent = "Event log";
  document.addEventListener("DOMContentLoaded", () => document.body.append(heading, out));
  const name = (target) => {
    if (!(target instanceof Element)) return target === window ? "window" : "document";
    return target.getAttribute("data-name") || target.id || target.tagName.toLowerCase();
  };
  const isTextEntry = (target) =>
    target instanceof Element && (target.matches("input, textarea") || target.closest("[contenteditable]") !== null);
  const record = (event) => {
    const entry = {
      t: Math.round(performance.now()),
      type: event.type,
      target: name(event.target),
      trusted: event.isTrusted,
      visibility: document.visibilityState,
      focus: document.hasFocus(),
    };
    if ("clientX" in event) {
      entry.x = Math.round(event.clientX);
      entry.y = Math.round(event.clientY);
    }
    if ("key" in event && !isTextEntry(event.target)) entry.key = event.key;
    events.push(entry);
    out.textContent += JSON.stringify(entry) + "\n";
  };
  const types = ["pointermove", "mousemove", "pointerover", "pointerdown", "mousedown", "pointerup", "mouseup", "click", "dblclick", "contextmenu", "keydown", "input", "change", "focusin", "submit"];
  for (const type of types) document.addEventListener(type, record, true);
  document.addEventListener("visibilitychange", record);
  window.addEventListener("focus", record);
  window.addEventListener("blur", record);
  window.speedwaveCount = (type, target) => events.filter((e) => e.type === type && (target === undefined || e.target === target)).length;
})();
