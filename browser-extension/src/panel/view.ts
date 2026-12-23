import { hostOf } from "../sw/origin.ts";
import { screenshotSites } from "../sw/verdict.ts";
import type { ConsentAnswer, ConsentMode, ErrorCode, Level, SitesMode, UserStep } from "../sw/protocol.ts";
import { charCount } from "../shared/chars.ts";
import { byAction, chordText, lengthText, plural, type PerAction } from "../shared/descriptions.ts";
import type { ActionView, HistoryOutcome, LinkState, PendingConsent, SessionState, StopCause } from "../shared/types.ts";

export type AgentState = "paused" | "waiting" | "step" | "working" | "idle";

interface AgentActivity {
  halted: boolean;
  asking: boolean;
  step: boolean;
  running: boolean;
}

interface DockLabel {
  label: string;
  sub: string;
}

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

const CONNECTION_LABEL: Record<LinkState, string> = {
  disconnected: "Not connected",
  connecting: "Connecting",
  host_missing: "Not connected",
  host_forbidden: "Not connected",
  desktop_unavailable: "Not connected",
  unpaired: "Not paired",
  pairing: "Pairing",
  code: "Pairing",
  authenticating: "Connecting",
  ready: "Connected",
  update_extension: "Not connected",
  update_desktop: "Not connected",
  failed: "Not connected",
};

const STATE_LABEL: Record<AgentState, string> = {
  paused: "Paused",
  waiting: "Waiting for you",
  step: "Your turn",
  working: "Agent working",
  idle: "Agent idle",
};

interface RequestCopy {
  verb: string;
  name: string | null;
}

interface OriginParts {
  scheme: string;
  sub: string;
  domain: string;
  tail: string;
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
  "workers.dev",
  "web.app",
  "firebaseapp.com",
  "ngrok.io",
  "ngrok-free.app",
  "sharepoint.com",
  "officeapps.live.com",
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

const REQUEST_COPY: PerAction<RequestCopy> = {
  click: (args, view) => named(view, clickVerb(view, args.button, args.click_count), "an unnamed element"),
  type: (args, view) => named(view, typeVerb(args.text, args.replace), "an unnamed field"),
  select: (args, view) => named(view, `choose ${plural(args.values.length, "option")} in`, "an unnamed field"),
  press_key: (args, view) => (view.name === "" ? { verb: `press ${args.key}`, name: null } : { verb: `press ${args.key} in`, name: view.name }),
  hover: (_args, view) => named(view, "point at", "an unnamed element"),
  wait: () => ({ verb: "wait for the page", name: null }),
  dialog_respond: (args) => ({ verb: args.accept ? "accept the page dialog" : "dismiss the page dialog", name: null }),
  upload: (args, view) => named(view, `upload ${plural(args.files.length, "file")} to`, "an unnamed field"),
  navigate: (args) => ({ verb: navigateVerb(args.url, args.history), name: null }),
  close_tab: () => ({ verb: "close the tab", name: null }),
  click_point: (args) => ({ verb: pointClick(args.click_count, args.modifiers.length > 0), name: null }),
  type_focus: (args, view) => named(view, typeVerb(args.text, false), "the focused field"),
  press_chord: (args, view) => {
    const verb = `press ${chordText(args.key, args.repeat)}`;
    return view.name === "" ? { verb, name: null } : { verb: `${verb} in`, name: view.name };
  },
};

export type OutcomeTone = "ok" | "no" | "you" | "wait" | "fail";

const OUTCOME_TEXT: Partial<Record<HistoryOutcome, string>> = {
  done: "done",
  denied: "denied by you",
  user_step: "handed to you",
  USER_STEP: "handed to you",
  HUMAN_TAKEOVER_REQUIRED: "handed to you",
  USER_DENIED: "denied by you",
  CONSENT_DENIED: "denied by you",
  CONSENT_PENDING: "waiting for your approval",
  CONSENT_EXPIRED: "approval expired",
  PREPARE_EXPIRED: "expired",
  TARGET_OBSCURED: "covered by another element",
  TARGET_CHANGED: "the page changed",
  TARGET_NOT_FOUND: "element not found",
  STALE_REF: "element no longer on the page",
  NOT_ACTIONABLE: "element cannot take it",
  INPUT_UNCONFIRMED: "input not confirmed",
  ACTION_FAILED: "action failed",
  DIALOG_OPEN: "a page dialog is open",
  TIMEOUT: "timed out",
  TAB_UNAVAILABLE: "tab unavailable",
  TAB_NOT_IN_SESSION: "tab not in the session",
  TAB_NOT_VISIBLE: "tab not visible",
  TAB_NOT_OPENED_BY_AGENT: "tab not opened by the agent",
  NAV_BLOCKED: "navigation blocked",
  NAVIGATION_FAILED: "page did not open",
  URL_NOT_FROM_PAGE: "address not from the page",
  OUT_OF_SCOPE: "site not allowed",
  ORIGIN_NOT_ALLOWED: "site not allowed",
  FRAME_OUT_OF_SCOPE: "frame of a site not allowed",
  ORIGIN_DENIED_FIXED: "site blocked",
  ORIGIN_FORBIDDEN: "site blocked",
  HALTED: "paused",
  STOPPED_BY_USER: "paused",
  BLOCKED_BY_OTHER_EXTENSION: "blocked by another extension",
  DEBUGGER_DETACHED: "debugging stopped",
  CAPTURE_FAILED: "capture failed",
  SCREENSHOT_DISABLED: "screenshots off",
  SCREENSHOT_BLOCKED_BY_PII_POLICY: "screenshots off",
  SCREENSHOT_BLOCKED_BY_BROWSER_POLICY: "screenshots blocked by Chrome policy",
  SCREENSHOT_OUTDATED: "screenshot out of date",
  ACTION_BLOCKED_BY_POLICY: "not allowed at this level",
  BROWSE_DISABLED: "not allowed at this level",
  ACT_DISABLED: "not allowed at this level",
};

const OUTCOME_TONE: Partial<Record<HistoryOutcome, OutcomeTone>> = {
  done: "ok",
  denied: "no",
  USER_DENIED: "no",
  CONSENT_DENIED: "no",
  user_step: "you",
  USER_STEP: "you",
  HUMAN_TAKEOVER_REQUIRED: "you",
  CONSENT_PENDING: "wait",
};

const ANSWER_FLASH: Record<ConsentAnswer, string> = {
  deny: "Action denied.",
  once: "Action allowed once.",
  task: "Allowed on this site until the task ends.",
};

const LEVEL_TEXT: Record<Level, string> = {
  view: "View only",
  browse: "Browse",
  act: "Browse and act",
};

const CONSENT_TEXT: Record<ConsentMode, string> = {
  ask: "Careful",
  relaxed: "Relaxed",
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

const OUTDATED_CROP = "The page changed since the agent's screenshot. Deny, and the agent can take a new one.";
const MISSING_CROP = "The marked place cannot be shown here. Deny, and the agent can try again.";

export const FLASH_MS = 4000;

export function linkText(state: LinkState): string {
  return STATE_TEXT[state];
}

export function errorText(code: string): string {
  const text = ERROR_TEXT[code];
  return text === undefined ? `Something went wrong (${code}).` : `${text} (${code})`;
}

export function connectionLabel(state: LinkState): string {
  return CONNECTION_LABEL[state];
}

export function sessionPills(session: Pick<SessionState, "level" | "consent" | "sites">): string[] {
  const consent = session.level === "act" ? [CONSENT_TEXT[session.consent]] : [];
  return [LEVEL_TEXT[session.level], ...consent, SITES_TEXT[session.sites.mode]];
}

export function screenshotPill(session: Pick<SessionState, "level" | "showActions" | "screenshotSites">): string | null {
  return screenshotSites(session).length > 0 ? "works from screenshots" : null;
}

export function agentState(now: AgentActivity): AgentState {
  if (now.halted) {
    return "paused";
  }
  if (now.asking) {
    return "waiting";
  }
  if (now.step) {
    return "step";
  }
  return now.running ? "working" : "idle";
}

export function stateLabel(state: AgentState): string {
  return STATE_LABEL[state];
}

export function dockLabel(state: AgentState, tabs: number): DockLabel {
  switch (state) {
    case "working":
      return { label: "Agent is working", sub: `in ${plural(tabs, "tab")}` };
    case "waiting":
      return { label: "Agent is waiting", sub: "for your decision above" };
    case "step":
      return { label: "Agent is waiting", sub: "for you to finish your step" };
    case "paused":
      return { label: "Agent is paused", sub: "resume to let it continue" };
    case "idle":
      return { label: "Agent is idle", sub: `${plural(tabs, "tab")} in the session` };
  }
}

export function stopText(cause: StopCause | null, level: Level): string {
  const reach = level === "act" ? "read or act in the tabs" : "read the tabs";
  switch (cause ?? "person") {
    case "chrome_bar":
      return `Paused because Cancel was pressed on the browser's debugging bar. The agent cannot ${reach} until you resume.`;
    case "desktop":
      return `Paused in Speedwave Desktop. The agent cannot ${reach} until you resume here.`;
    case "person":
      return `Paused. The agent cannot ${reach} until you resume.`;
  }
}

export function consentCopy(consent: PendingConsent, projectLabel: string): ConsentCopy {
  const host = hostOf(consent.origin);
  const site = `${host} is not on the site list of ${projectLabel}. Allowing adds it to that list in Speedwave Desktop. Read the site name before you approve.`;
  const address = " The agent built the address below; it can carry data from the conversation. Read it before you approve.";
  return {
    host,
    body: consent.address === null ? site : `${site}${address}`,
    allow: "Allow and add to project",
    deny: "Deny for this session",
  };
}

export function originParts(origin: string): OriginParts {
  const match = /^([a-z][a-z0-9+.-]*:\/\/)(\[[0-9a-f:]+\]|[^:/]+)(:[0-9]+)?$/i.exec(origin);
  if (match === null) {
    return { scheme: "", sub: "", domain: origin, tail: "" };
  }
  const [, scheme = "", written = "", port = ""] = match;
  const host = written.endsWith(".") ? written.slice(0, -1) : written;
  const tail = `${written.slice(host.length)}${port}`;
  const labels = host.split(".");
  if (host.startsWith("[") || /^[0-9.]+$/.test(host) || labels.length <= 2) {
    return { scheme, sub: "", domain: host, tail };
  }
  const domain = labels.slice(-registrableLabels(labels)).join(".");
  return { scheme, sub: host.slice(0, host.length - domain.length), domain, tail };
}

export function requestCopy(view: ActionView): RequestCopy {
  return byAction(REQUEST_COPY, view);
}

export function outcomeText(outcome: HistoryOutcome): string {
  return OUTCOME_TEXT[outcome] ?? `failed (${outcome})`;
}

export function outcomeTone(outcome: HistoryOutcome): OutcomeTone {
  return OUTCOME_TONE[outcome] ?? "fail";
}

export function answerFlash(answer: ConsentAnswer): string {
  return ANSWER_FLASH[answer];
}

export function siteFlash(allow: boolean): string {
  return allow ? "Site allowed." : "Site denied for this session.";
}

export function cropNotice(code: ErrorCode | null): string {
  return code === "SCREENSHOT_OUTDATED" ? OUTDATED_CROP : MISSING_CROP;
}

export function stepReason(step: UserStep): string {
  return STEP_REASON[step];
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

function registrableLabels(labels: readonly string[]): number {
  for (let size = labels.length - 1; size >= 2; size--) {
    if (MULTI_PART_SUFFIXES.has(labels.slice(-size).join("."))) {
      return size + 1;
    }
  }
  return 2;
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

function typeVerb(text: string, replace: boolean): string {
  if (!replace) {
    return `type ${lengthText(charCount(text))} in`;
  }
  return text === "" ? "clear" : `replace the value with ${lengthText(charCount(text))} in`;
}

function navigateVerb(url: string | null, history: string | null): string {
  if (history === "reload") {
    return "reload the page";
  }
  if (history !== null) {
    return `go ${history} to this address`;
  }
  return url === null ? "follow a link to this address" : "open this address";
}

function pointClick(clicks: number, shift: boolean): string {
  const verb = `${shift ? "shift-" : ""}${clicks > 1 ? "double-click" : "click"} the marked place`;
  return `${verb.charAt(0).toUpperCase()}${verb.slice(1)}`;
}

function named(view: ActionView, verb: string, unnamed: string): RequestCopy {
  return view.name === "" ? { verb: `${verb} ${unnamed}`, name: null } : { verb, name: view.name };
}
