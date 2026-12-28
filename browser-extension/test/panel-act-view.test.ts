import assert from "node:assert/strict";
import { test } from "node:test";
import { fileName, originParts, requestCopy, sizeText, stepReason } from "../src/panel/view.ts";
import { actionDescription, lengthText } from "../src/shared/descriptions.ts";
import type { ActionView } from "../src/shared/types.ts";
import type { ActionArgs } from "../src/sw/protocol.ts";

function view(action: ActionArgs, extra: Partial<ActionView> = {}): ActionView {
  return {
    action,
    kind: "interact",
    name: "Save changes",
    topOrigin: "https://jira.example.com",
    frameOrigin: "https://jira.example.com",
    destinationOrigin: null,
    address: null,
    pageTitle: "Issue",
    row: "",
    fields: [],
    ...extra,
  };
}

test("the registrable domain is the last two labels, or three under a listed multi-part suffix", () => {
  assert.deepEqual(originParts("https://jira.example.com"), { scheme: "https://", sub: "jira.", domain: "example.com", tail: "" });
  assert.deepEqual(originParts("https://ci-runner-eu-west-1-preview.internal.apps.jira.example.co.uk"), {
    scheme: "https://",
    sub: "ci-runner-eu-west-1-preview.internal.apps.jira.",
    domain: "example.co.uk",
    tail: "",
  });
  assert.deepEqual(originParts("https://sklep.firma.com.pl:8443"), { scheme: "https://", sub: "sklep.", domain: "firma.com.pl", tail: ":8443" });
  assert.deepEqual(originParts("https://team.github.io"), { scheme: "https://", sub: "", domain: "team.github.io", tail: "" });
  assert.deepEqual(originParts("https://example.com"), { scheme: "https://", sub: "", domain: "example.com", tail: "" });
  assert.deepEqual(originParts("https://co.uk"), { scheme: "https://", sub: "", domain: "co.uk", tail: "" });
});

test("a trailing dot is not part of the registrable domain, so a lookalike host shows its real domain", () => {
  assert.deepEqual(originParts("https://accounts.google.com.evil.co."), {
    scheme: "https://",
    sub: "accounts.google.com.",
    domain: "evil.co",
    tail: ".",
  });
  assert.deepEqual(originParts("https://accounts.google.com.evil.co.uk.:8443"), {
    scheme: "https://",
    sub: "accounts.google.com.",
    domain: "evil.co.uk",
    tail: ".:8443",
  });
});

test("on a multi-tenant suffix the tenant label is part of the emphasised domain", () => {
  const domain = (origin: string): string => originParts(origin).domain;
  assert.equal(domain("https://app.tenant.workers.dev"), "tenant.workers.dev");
  assert.equal(domain("https://abc123.ngrok.io"), "abc123.ngrok.io");
  assert.equal(domain("https://abc123.ngrok-free.app"), "abc123.ngrok-free.app");
  assert.equal(domain("https://preview.site.vercel.app"), "site.vercel.app");
  assert.equal(domain("https://x.site.netlify.app"), "site.netlify.app");
  assert.equal(domain("https://branch.proj.pages.dev"), "proj.pages.dev");
  assert.equal(domain("https://app.herokuapp.com"), "app.herokuapp.com");
  assert.equal(domain("https://api.azurewebsites.net"), "api.azurewebsites.net");
  assert.equal(domain("https://d111.cloudfront.net"), "d111.cloudfront.net");
  assert.equal(domain("https://contoso.sharepoint.com"), "contoso.sharepoint.com");
  assert.equal(domain("https://contoso-my.sharepoint.com"), "contoso-my.sharepoint.com");
  assert.equal(domain("https://excel.officeapps.live.com"), "excel.officeapps.live.com");
  assert.equal(domain("https://x.evil.officeapps.live.com"), "evil.officeapps.live.com");
  assert.equal(domain("https://outlook.live.com"), "live.com");
  assert.equal(domain("https://sharepoint.com"), "sharepoint.com");
  assert.equal(domain("https://team.github.io"), "team.github.io");
});

test("an address, localhost or an unparsable origin is emphasised whole", () => {
  assert.deepEqual(originParts("http://localhost:18081"), { scheme: "http://", sub: "", domain: "localhost", tail: ":18081" });
  assert.deepEqual(originParts("http://10.0.0.12:8080"), { scheme: "http://", sub: "", domain: "10.0.0.12", tail: ":8080" });
  assert.deepEqual(originParts("http://[::1]:3000"), { scheme: "http://", sub: "", domain: "[::1]", tail: ":3000" });
  assert.deepEqual(originParts("not an origin"), { scheme: "", sub: "", domain: "not an origin", tail: "" });
});

test("the consent window names the action from the extension's own prepared action", () => {
  const click = { click: { element: "e1", button: "left", click_count: 1 } } as const;
  assert.deepEqual(requestCopy(view(click)), { verb: "click", name: "Save changes" });
  assert.deepEqual(requestCopy(view(click, { kind: "submit", name: "Create issue" })), { verb: "submit the form with", name: "Create issue" });
  assert.deepEqual(requestCopy(view(click, { kind: "delete" })), { verb: "delete with", name: "Save changes" });
  assert.deepEqual(requestCopy(view({ click: { element: "e1", button: "right", click_count: 1 } })).verb, "right-click");
  assert.deepEqual(requestCopy(view({ click: { element: "e1", button: "left", click_count: 2 } })).verb, "double-click");
  assert.deepEqual(requestCopy(view(click, { name: "" })), { verb: "click an unnamed element", name: null });
  assert.deepEqual(requestCopy(view({ type: { element: "e4", text: "7", replace: false } }, { kind: "input", name: "Comment" })), {
    verb: "type 1 character in",
    name: "Comment",
  });
  assert.deepEqual(requestCopy(view({ type: { element: "e4", text: "zażółć 🙂", replace: false } }, { name: "" })), {
    verb: "type 8 characters in an unnamed field",
    name: null,
  });
  assert.deepEqual(requestCopy(view({ type: { element: "e4", text: "test", replace: true } }, { name: "Notes" })), {
    verb: "replace the value with 4 characters in",
    name: "Notes",
  });
  assert.deepEqual(requestCopy(view({ type: { element: "e4", text: "", replace: true } }, { name: "Notes" })), { verb: "clear", name: "Notes" });
  assert.deepEqual(requestCopy(view({ select: { element: "e2", values: ["Code Review"] } }, { name: "Status" })).verb, "choose 1 option in");
  assert.deepEqual(requestCopy(view({ press_key: { key: "Enter", element: null } }, { name: "" })), { verb: "press Enter", name: null });
  assert.deepEqual(requestCopy(view({ press_key: { key: "ArrowDown", element: null } }, { name: "Cell" })), { verb: "press ArrowDown in", name: "Cell" });
  assert.deepEqual(requestCopy(view({ hover: { element: "e9" } })).verb, "point at");
  assert.deepEqual(requestCopy(view({ wait: { ms: 100, text: null, navigation: null } })), { verb: "wait for the page", name: null });
  assert.deepEqual(requestCopy(view({ dialog_respond: { accept: true, prompt_text: null } })), { verb: "accept the page dialog", name: null });
  assert.deepEqual(requestCopy(view({ dialog_respond: { accept: false, prompt_text: null } })).verb, "dismiss the page dialog");
  const files = [
    { path: "/p/docs/report.pdf", bytes: 52_311 },
    { path: "/p/a.csv", bytes: 1 },
  ];
  assert.deepEqual(requestCopy(view({ upload: { element: "e5", files } }, { name: "Attachment" })), { verb: "upload 2 files to", name: "Attachment" });
  assert.deepEqual(requestCopy(view({ navigate: { url: "https://x.example/a", link: null, history: null } })), { verb: "open this address", name: null });
  assert.deepEqual(requestCopy(view({ navigate: { url: null, link: "e3", history: null } })).verb, "follow a link to this address");
  assert.deepEqual(requestCopy(view({ navigate: { url: null, link: null, history: "back" } })).verb, "go back to this address");
  assert.deepEqual(requestCopy(view({ navigate: { url: null, link: null, history: "reload" } })).verb, "reload the page");
  assert.deepEqual(requestCopy(view({ close_tab: {} })), { verb: "close the tab", name: null });
});

test("the action description never carries the typed text and names waiting as waiting for the page", () => {
  assert.equal(actionDescription(view({ click: { element: "e1", button: "left", click_count: 1 } })), 'Clicking "Save changes"');
  const secret = "Gotowe, PR #12";
  const typing = actionDescription(view({ type: { element: "e4", text: secret, replace: false } }, { name: "Comment" }));
  assert.equal(typing, 'Typing 14 characters in "Comment"');
  assert.doesNotMatch(typing, /Gotowe/);
  assert.equal(
    actionDescription(view({ type: { element: "e4", text: secret, replace: true } }, { name: "Comment" })),
    'Replacing the value with 14 characters in "Comment"',
  );
  assert.equal(actionDescription(view({ type: { element: "e4", text: "", replace: true } }, { name: "Comment" })), 'Clearing "Comment"');
  assert.equal(actionDescription(view({ wait: { ms: null, text: "Saved", navigation: null } })), "Waiting for the page");
  assert.equal(actionDescription(view({ select: { element: "e2", values: ["A", "B"] } }, { name: "Labels" })), 'Choosing 2 options in "Labels"');
  assert.equal(actionDescription(view({ press_key: { key: "Enter", element: null } })), "Pressing Enter");
  assert.equal(actionDescription(view({ hover: { element: "e9" } }, { name: "" })), "Pointing at an unnamed element");
  assert.equal(actionDescription(view({ dialog_respond: { accept: true, prompt_text: "tak" } })), "Answering the page dialog");
  assert.equal(actionDescription(view({ upload: { element: "e5", files: [{ path: "/p/a", bytes: 1 }] } }, { name: "File" })), 'Uploading 1 file to "File"');
  assert.equal(
    actionDescription(view({ navigate: { url: "https://docs.example.org/x?q=1", link: null, history: null } }, { address: "https://docs.example.org/x?q=1" })),
    "Opening docs.example.org",
  );
  assert.equal(actionDescription(view({ navigate: { url: null, link: null, history: "forward" } })), "Going forward");
  assert.equal(actionDescription(view({ navigate: { url: null, link: null, history: "reload" } })), "Reloading the page");
  assert.equal(actionDescription(view({ close_tab: {} })), "Closing the tab");
});

test("every user step has a reason for the panel", () => {
  assert.equal(stepReason("password"), "signing in");
  assert.equal(stepReason("payment"), "a payment");
  assert.equal(stepReason("grant"), "granting access");
  assert.equal(stepReason("captcha"), "a CAPTCHA");
  assert.equal(stepReason("show_password"), "showing a password");
  assert.equal(stepReason("one_time_code"), "entering a one-time code");
  assert.equal(stepReason("credential_page"), "a page with credentials");
  assert.equal(stepReason("sensitive_page"), "a sensitive page");
});

test("lengths, sizes and file names read as the window shows them", () => {
  assert.equal(lengthText(0), "0 characters");
  assert.equal(lengthText(1), "1 character");
  assert.equal(sizeText(3), "3 bytes");
  assert.equal(sizeText(1), "1 byte");
  assert.equal(sizeText(52_311), "51 KB");
  assert.equal(sizeText(10_276_045), "9.8 MB");
  assert.equal(fileName("/Users/me/docs/report.pdf"), "report.pdf");
  assert.equal(fileName("C:\\work\\a.txt"), "a.txt");
  assert.equal(fileName("plain"), "plain");
});

test("a point click asks to click the marked place and keeps the node's name out of the title", () => {
  const point = (click_count: number, modifiers: "shift"[] = []): ActionArgs => ({ click_point: { coordinate: [10, 10], click_count, modifiers } });
  assert.deepEqual(requestCopy(view(point(1), { name: "Grid" })), { verb: "Click the marked place", name: null });
  assert.deepEqual(requestCopy(view(point(2))).verb, "Double-click the marked place");
  assert.deepEqual(requestCopy(view(point(1, ["shift"]))).verb, "Shift-click the marked place");
  assert.deepEqual(requestCopy(view(point(2, ["shift"]))).verb, "Shift-double-click the marked place");
  assert.equal(actionDescription(view(point(1), { name: "Grid" })), 'Clicking a point in "Grid"');
  assert.equal(actionDescription(view(point(2), { name: "" })), "Double-clicking a point of the page");
});

test("typing to the focus names the focused node, and a chord says how often it is pressed", () => {
  assert.deepEqual(requestCopy(view({ type_focus: { text: "Jan\tKowalski" } }, { name: "" })), { verb: "type 12 characters in the focused field", name: null });
  assert.deepEqual(requestCopy(view({ type_focus: { text: "7" } }, { name: "Cell B2" })), { verb: "type 1 character in", name: "Cell B2" });
  assert.deepEqual(requestCopy(view({ press_chord: { key: "Ctrl+B", repeat: 1 } }, { name: "" })), { verb: "press Ctrl+B", name: null });
  assert.deepEqual(requestCopy(view({ press_chord: { key: "Tab", repeat: 12 } }, { name: "Cell B2" })), { verb: "press Tab 12 times in", name: "Cell B2" });
  assert.equal(actionDescription(view({ press_chord: { key: "Shift+ArrowDown", repeat: 3 } })), "Pressing Shift+ArrowDown 3 times");
  assert.equal(actionDescription(view({ press_chord: { key: "F2", repeat: 1 } })), "Pressing F2");
});
