import assert from "node:assert/strict";
import { test } from "node:test";
import { actionDescription, fileName, lengthText, originParts, requestCopy, sizeText, stepReason } from "../src/panel/view.ts";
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
  assert.deepEqual(originParts("https://jira.example.com"), { scheme: "https://", sub: "jira.", domain: "example.com", port: "" });
  assert.deepEqual(originParts("https://ci-runner-eu-west-1-preview.internal.apps.jira.example.co.uk"), {
    scheme: "https://",
    sub: "ci-runner-eu-west-1-preview.internal.apps.jira.",
    domain: "example.co.uk",
    port: "",
  });
  assert.deepEqual(originParts("https://sklep.firma.com.pl:8443"), { scheme: "https://", sub: "sklep.", domain: "firma.com.pl", port: ":8443" });
  assert.deepEqual(originParts("https://team.github.io"), { scheme: "https://", sub: "", domain: "team.github.io", port: "" });
  assert.deepEqual(originParts("https://example.com"), { scheme: "https://", sub: "", domain: "example.com", port: "" });
  assert.deepEqual(originParts("https://co.uk"), { scheme: "https://", sub: "", domain: "co.uk", port: "" });
});

test("an address, localhost or an unparsable origin is emphasised whole", () => {
  assert.deepEqual(originParts("http://localhost:18081"), { scheme: "http://", sub: "", domain: "localhost", port: ":18081" });
  assert.deepEqual(originParts("http://10.0.0.12:8080"), { scheme: "http://", sub: "", domain: "10.0.0.12", port: ":8080" });
  assert.deepEqual(originParts("http://[::1]:3000"), { scheme: "http://", sub: "", domain: "[::1]", port: ":3000" });
  assert.deepEqual(originParts("not an origin"), { scheme: "", sub: "", domain: "not an origin", port: "" });
});

test("the consent window names the action from the extension's own prepared action", () => {
  const click = { click: { element: "e1", button: "left", click_count: 1 } } as const;
  assert.deepEqual(requestCopy(view(click)), { verb: "click", name: "Save changes" });
  assert.deepEqual(requestCopy(view(click, { kind: "submit", name: "Create issue" })), { verb: "submit the form with", name: "Create issue" });
  assert.deepEqual(requestCopy(view(click, { kind: "delete" })), { verb: "delete with", name: "Save changes" });
  assert.deepEqual(requestCopy(view({ click: { element: "e1", button: "right", click_count: 1 } })).verb, "right-click");
  assert.deepEqual(requestCopy(view({ click: { element: "e1", button: "left", click_count: 2 } })).verb, "double-click");
  assert.deepEqual(requestCopy(view(click, { name: "" })), { verb: "click an unnamed element", name: null });
  assert.deepEqual(requestCopy(view({ type: { element: "e4", text: "7" } }, { kind: "input", name: "Comment" })), {
    verb: "type 1 character in",
    name: "Comment",
  });
  assert.deepEqual(requestCopy(view({ type: { element: "e4", text: "zażółć 🙂" } }, { name: "" })), {
    verb: "type 8 characters in an unnamed field",
    name: null,
  });
  assert.deepEqual(requestCopy(view({ select: { element: "e2", values: ["Code Review"] } }, { name: "Status" })).verb, "choose 1 option in");
  assert.deepEqual(requestCopy(view({ press_key: { key: "Enter" } }, { name: "" })), { verb: "press Enter", name: null });
  assert.deepEqual(requestCopy(view({ press_key: { key: "ArrowDown" } }, { name: "Cell" })), { verb: "press ArrowDown in", name: "Cell" });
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
  const typing = actionDescription(view({ type: { element: "e4", text: secret } }, { name: "Comment" }));
  assert.equal(typing, 'Typing 14 characters in "Comment"');
  assert.doesNotMatch(typing, /Gotowe/);
  assert.equal(actionDescription(view({ wait: { ms: null, text: "Saved", navigation: null } })), "Waiting for the page");
  assert.equal(actionDescription(view({ select: { element: "e2", values: ["A", "B"] } }, { name: "Labels" })), 'Choosing 2 options in "Labels"');
  assert.equal(actionDescription(view({ press_key: { key: "Enter" } })), "Pressing Enter");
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
