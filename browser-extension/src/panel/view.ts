import { hostOf } from "../sw/origin.ts";
import type { Level, SitesMode, UserStep } from "../sw/protocol.ts";
import type { ActionView, LinkState, PendingConsent, SessionState, StopCause } from "../shared/types.ts";

interface ConsentCopy {
  host: string;
  body: string;
  allow: string;
  deny: string;
}

const STATE_TEXT: Record<LinkState, string> = {
  disconnected: "Not connected to Speedwave Desktop.",
  connecting: "Connecting to Speedwave Desktop...",
  host_missing:
    "Speedwave Desktop is not reachable from this browser. Turn on the Browser integration in a project in Speedwave Desktop, or install Speedwave Desktop.",
  host_forbidden: "Speedwave Desktop does not accept this build of the extension.",
  desktop_unavailable: "Speedwave Desktop is not running.",
  unpaired: "This browser is not paired with Speedwave Desktop yet.",
  pairing: "Pairing...",
  code: "Type this code in Speedwave Desktop:",
  authenticating: "Checking the pairing...",
  ready: "Connected",
  update_extension: "Update the Speedwave extension to work with this Speedwave Desktop.",
  update_desktop: "Update Speedwave Desktop to work with this extension.",
  failed: "The connection to Speedwave Desktop failed.",
};

interface RequestCopy {
  verb: string;
  name: string | null;
}

interface OriginParts {
  scheme: string;
  sub: string;
  domain: string;
  port: string;
}

const MULTI_PART_SUFFIXES: ReadonlySet<string> = new Set([
  "co.uk",
  "org.uk",
  "ac.uk",
  "gov.uk",
  "com.pl",
  "net.pl",
  "org.pl",
  "edu.pl",
  "gov.pl",
  "com.au",
  "net.au",
  "org.au",
  "co.nz",
  "co.jp",
  "com.br",
  "co.za",
  "co.in",
  "com.cn",
  "com.tr",
  "com.mx",
  "github.io",
  "gitlab.io",
  "herokuapp.com",
  "appspot.com",
  "blogspot.com",
  "cloudfront.net",
  "azurewebsites.net",
  "vercel.app",
  "netlify.app",
  "pages.dev",
  "web.app",
  "firebaseapp.com",
]);

const STEP_REASON: Record<UserStep, string> = {
  password: "signing in",
  one_time_code: "entering a one-time code",
  payment: "a payment",
  captcha: "a CAPTCHA",
  grant: "granting access",
  show_password: "showing a password",
  credential_page: "a page with credentials",
  sensitive_page: "a sensitive page",
};

const LEVEL_TEXT: Record<Level, string> = {
  view: "View only",
  browse: "Browse",
  act: "Browse and act",
};

const SITES_TEXT: Record<SitesMode, string> = {
  list: "only sites on the list",
  ask: "asks about new sites",
};


const ERROR_TEXT: Record<string, string> = {
  NO_PROJECT: "The project in Speedwave Desktop changed. Check the project below and add the tab again.",
  ORIGIN_DENIED_FIXED: "This site cannot be added to a session.",
  SESSION_BUSY: "Another project already has a session in this browser. End it first.",
  PAIRING_REVOKED: "Speedwave Desktop removed the pairing with this browser. Pair again.",
  NOT_PAIRED: "This browser is not paired with Speedwave Desktop.",
  AUTH_FAILED: "Speedwave Desktop did not accept this browser's pairing. Pair again.",
  BAD_MAC: "Speedwave Desktop did not accept this browser's pairing. Pair again.",
  PAIRING_NOT_STARTED: "Start the pairing in Speedwave Desktop first.",
  INTEGRATION_DISABLED: "The Browser integration is off in this project in Speedwave Desktop.",
  DISABLED_BY_ORGANIZATION: "Your organization turned off the Browser integration.",
  DISABLED_BY_POLICY: "A policy in Speedwave Desktop turned off the Browser integration.",
  INSTANCE_NOT_ALLOWED: "This Speedwave Desktop does not accept this browser.",
  UPDATE_DESKTOP: "Update Speedwave Desktop to work with this extension.",
  UPDATE_EXTENSION: "Update the Speedwave extension to work with this Speedwave Desktop.",
  TAB_UNAVAILABLE: "This tab cannot be added. Reload it and try again.",
  TIMEOUT: "Speedwave Desktop did not answer in time. Try again.",
};

export const FLASH_MS = 4000;

export function linkText(state: LinkState): string {
  return STATE_TEXT[state];
}

export function errorText(code: string): string {
  const text = ERROR_TEXT[code];
  return text === undefined ? `Something went wrong (${code}).` : `${text} (${code})`;
}

export function sessionSummary(session: Pick<SessionState, "projectLabel" | "level" | "sites">): string {
  return `${session.projectLabel} · ${LEVEL_TEXT[session.level]} · ${SITES_TEXT[session.sites.mode]}`;
}

export function stopText(cause: StopCause | null, level: Level): string {
  const reach = level === "act" ? "read or act in the tabs" : "read the tabs";
  switch (cause ?? "person") {
    case "chrome_bar":
      return `Paused because Cancel was pressed on Chrome's debugging bar. The agent cannot ${reach} until you resume.`;
    case "desktop":
      return `Paused in Speedwave Desktop. The agent cannot ${reach} until you resume here.`;
    case "person":
      return `Paused. The agent cannot ${reach} until you resume.`;
  }
}

export function consentCopy(consent: PendingConsent, projectLabel: string): ConsentCopy {
  const host = hostOf(consent.origin);
  if (consent.mode === "first_use") {
    return {
      host,
      body: `The agent wants to open ${host} for the first time in this browser. It is on the site list of ${projectLabel}. You approve each site once.`,
      allow: "Allow",
      deny: "Deny for this session",
    };
  }
  return {
    host,
    body: `${host} is not on the site list of ${projectLabel}. Allowing adds it to that list in Speedwave Desktop. Read the site name before you approve.`,
    allow: "Allow and add to project",
    deny: "Deny for this session",
  };
}

export function originParts(origin: string): OriginParts {
  const match = /^([a-z][a-z0-9+.-]*:\/\/)(\[[0-9a-f:]+\]|[^:/]+)(:[0-9]+)?$/i.exec(origin);
  if (match === null) {
    return { scheme: "", sub: "", domain: origin, port: "" };
  }
  const [, scheme = "", host = "", port = ""] = match;
  const labels = host.split(".");
  if (host.startsWith("[") || /^[0-9.]+$/.test(host) || labels.length <= 2) {
    return { scheme, sub: "", domain: host, port };
  }
  const kept = MULTI_PART_SUFFIXES.has(labels.slice(-2).join(".")) ? 3 : 2;
  const domain = labels.slice(-kept).join(".");
  return { scheme, sub: host.slice(0, host.length - domain.length), domain, port };
}

export function requestCopy(view: ActionView): RequestCopy {
  const { action } = view;
  const named = (verb: string, unnamed: string): RequestCopy =>
    view.name === "" ? { verb: `${verb} ${unnamed}`, name: null } : { verb, name: view.name };
  if ("click" in action) {
    return named(clickVerb(view, action.click.button, action.click.click_count), "an unnamed element");
  }
  if ("type" in action) {
    return named(`type ${count(action.type.text, "character")} in`, "an unnamed field");
  }
  if ("select" in action) {
    return named(`choose ${plural(action.select.values.length, "option")} in`, "an unnamed field");
  }
  if ("press_key" in action) {
    const key = action.press_key.key;
    return view.name === "" ? { verb: `press ${key}`, name: null } : { verb: `press ${key} in`, name: view.name };
  }
  if ("hover" in action) {
    return named("point at", "an unnamed element");
  }
  if ("upload" in action) {
    return named(`upload ${plural(action.upload.files.length, "file")} to`, "an unnamed field");
  }
  return { verb: pageVerb(view), name: null };
}

export function actionDescription(view: ActionView): string {
  const { action } = view;
  const target = (unnamed: string): string => (view.name === "" ? unnamed : `"${view.name}"`);
  if ("click" in action) {
    return `Clicking ${target("an unnamed element")}`;
  }
  if ("type" in action) {
    return `Typing ${count(action.type.text, "character")} in ${target("an unnamed field")}`;
  }
  if ("select" in action) {
    return `Choosing ${plural(action.select.values.length, "option")} in ${target("an unnamed field")}`;
  }
  if ("press_key" in action) {
    return `Pressing ${action.press_key.key}`;
  }
  if ("hover" in action) {
    return `Pointing at ${target("an unnamed element")}`;
  }
  if ("upload" in action) {
    return `Uploading ${plural(action.upload.files.length, "file")} to ${target("an unnamed field")}`;
  }
  if ("wait" in action) {
    return "Waiting for the page";
  }
  if ("dialog_respond" in action) {
    return "Answering the page dialog";
  }
  if ("navigate" in action) {
    const history = action.navigate.history;
    if (history !== null) {
      return { back: "Going back", forward: "Going forward", reload: "Reloading the page" }[history];
    }
    return view.address === null ? "Opening a page" : `Opening ${hostOfAddress(view.address)}`;
  }
  return "Closing the tab";
}

export function stepReason(step: UserStep): string {
  return STEP_REASON[step];
}

export function lengthText(length: number): string {
  return plural(length, "character");
}

export function sizeText(bytes: number): string {
  if (bytes < 1024) {
    return plural(bytes, "byte");
  }
  if (bytes < 1024 * 1024) {
    return `${Math.round(bytes / 1024)} KB`;
  }
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

function clickVerb(view: ActionView, button: string, clicks: number): string {
  if (view.kind === "delete") {
    return "delete with";
  }
  if (view.kind === "submit") {
    return "submit the form with";
  }
  if (clicks > 1) {
    return "double-click";
  }
  return button === "right" ? "right-click" : "click";
}

function pageVerb(view: ActionView): string {
  const { action } = view;
  if ("wait" in action) {
    return "wait for the page";
  }
  if ("dialog_respond" in action) {
    return action.dialog_respond.accept ? "accept the page dialog" : "dismiss the page dialog";
  }
  if ("navigate" in action) {
    const { url, history } = action.navigate;
    if (history === "reload") {
      return "reload the page";
    }
    if (history !== null) {
      return `go ${history} to this address`;
    }
    return url === null ? "follow a link to this address" : "open this address";
  }
  return "close the tab";
}

function count(text: string, noun: string): string {
  return plural([...text].length, noun);
}

function plural(n: number, noun: string): string {
  return `${n} ${noun}${n === 1 ? "" : "s"}`;
}

function hostOfAddress(address: string): string {
  try {
    return new URL(address).host;
  } catch {
    return address;
  }
}
