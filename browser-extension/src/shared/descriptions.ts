import { hostOf } from "../sw/origin.ts";
import type { Action, ActionArgs, Bodies, Chord, Op } from "../sw/protocol.ts";
import { charCount } from "./chars.ts";
import type { ActionView } from "./types.ts";

type ArgsOf<A extends Action> = Extract<ActionArgs, Record<A, unknown>>[A];

export type PerAction<T> = { [A in Action]: (args: ArgsOf<A>, view: ActionView) => T };

const DESCRIPTION: PerAction<string> = {
  click: (_args, view) => `Clicking ${target(view, "an unnamed element")}`,
  type: (args, view) => {
    const field = target(view, "an unnamed field");
    if (!args.replace) {
      return `Typing ${lengthText(charCount(args.text))} in ${field}`;
    }
    return args.text === "" ? `Clearing ${field}` : `Replacing the value with ${lengthText(charCount(args.text))} in ${field}`;
  },
  select: (args, view) => `Choosing ${plural(args.values.length, "option")} in ${target(view, "an unnamed field")}`,
  press_key: (args) => `Pressing ${args.key}`,
  hover: (_args, view) => `Pointing at ${target(view, "an unnamed element")}`,
  wait: () => "Waiting for the page",
  dialog_respond: () => "Answering the page dialog",
  upload: (args, view) => `Uploading ${plural(args.files.length, "file")} to ${target(view, "an unnamed field")}`,
  navigate: (args, view) => {
    if (args.history !== null) {
      return { back: "Going back", forward: "Going forward", reload: "Reloading the page" }[args.history];
    }
    return view.address === null ? "Opening a page" : `Opening ${hostOf(view.address)}`;
  },
  close_tab: () => "Closing the tab",
  click_point: (args, view) => `${args.click_count > 1 ? "Double-clicking" : "Clicking"} a point ${view.name === "" ? "of the page" : `in "${view.name}"`}`,
  type_focus: (args, view) => `Typing ${lengthText(charCount(args.text))} in ${target(view, "the focused field")}`,
  press_chord: (args) => `Pressing ${chordText(args.key, args.repeat)}`,
};

const OP_DESCRIPTION: Record<Op, (body: Bodies["op.call"]) => string> = {
  list_tabs: () => "Listing tabs",
  read_page: () => "Reading the page",
  screenshot: () => "Taking a screenshot",
  navigate: (body) => (body.url === null ? "Following a link" : `Opening ${hostOf(body.url)}`),
  open_tab: () => "Opening a link in a new tab",
  close_tab: () => "Closing the tab",
  scroll: () => "Scrolling the page",
};

export function actionDescription(view: ActionView): string {
  return byAction(DESCRIPTION, view);
}

export function opDescription(body: Bodies["op.call"]): string {
  return OP_DESCRIPTION[body.op](body);
}

export function siteDescription(origin: string): string {
  return `Site ${hostOf(origin)}`;
}

export function byAction<T>(table: PerAction<T>, view: ActionView): T {
  const action = Object.keys(view.action)[0] as Action;
  const entry = table[action] as (args: unknown, view: ActionView) => T;
  return entry((view.action as Record<string, unknown>)[action], view);
}

export function chordText(chord: Chord, repeat: number): string {
  return repeat > 1 ? `${chord} ${repeat} times` : chord;
}

export function lengthText(length: number): string {
  return plural(length, "character");
}

export function plural(n: number, noun: string): string {
  return `${n} ${noun}${n === 1 ? "" : "s"}`;
}

function target(view: ActionView, unnamed: string): string {
  return view.name === "" ? unnamed : `"${view.name}"`;
}
