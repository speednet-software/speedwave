import { parseUrl } from "./origin.ts";
import { isCaptchaFrame, protectedPage } from "./pages.ts";
import type { ActionArgs, ActionKind, UserStep } from "./protocol.ts";
import { mentions, type Vocabulary } from "./vocabulary.ts";

interface FieldFacts {
  backendNodeId: number;
  name: string;
  inputType: string | null;
  autocomplete: string | null;
  attributes: string;
  wasPassword: boolean;
}

export interface TargetNode extends FieldFacts {
  role: string;
  description: string;
  tag: string;
  submitsForm: boolean;
  text: string;
}

export interface FormField extends FieldFacts {
  value: string;
  checked: boolean | null;
  visible: boolean;
  textEntry: boolean;
}

export interface FormContext {
  method: string;
  actionUrl: string | null;
  search: boolean;
  defaultButtonName: string | null;
  fields: FormField[];
}

interface ClassifyInput {
  action: ActionArgs;
  pageUrl: string;
  frameUrl: string;
  target: TargetNode | null;
  form: FormContext | null;
  destinationUrl: string | null;
  nearbyText: string;
  dialogMessage: string | null;
  sensitivePages: readonly string[];
}

export interface Classification {
  kind: ActionKind;
  userStep: UserStep | null;
}

export interface Explained {
  classification: Classification;
  stepField: string | null;
}

interface Judged extends Classification {
  field: string | null;
}

const AMOUNT =
  /(?:\d[\d\s.,]*\s?(?:zł|pln|eur|usd|gbp|chf|€|\$|£)(?![\p{L}\p{N}]))|(?:(?:€|\$|£|pln|eur|usd|gbp)\s?\d)/iu;
const CONSENT_PATH = /oauth|authori[sz]e|consent/i;
const DESTRUCTIVE_ATTRIBUTE = /delete|remove|destroy|trash|discard/i;
const CARD_DIGITS = /\d(?:[ -]?\d){12,18}/g;
const TEXT_INPUT_TYPES = new Set(["text", "search", "email", "url", "tel", "number", "password"]);
const FIELD_STEPS: ReadonlySet<UserStep> = new Set<UserStep>(["password", "one_time_code", "payment"]);
const HEAVIER_THAN_INPUT: ReadonlySet<ActionKind> = new Set<ActionKind>(["submit", "delete"]);
const MAX_SIGN_IN_TEXT_FIELDS = 2;
const ACCOUNT_AUTOFILL = new Set(["username", "email"]);

export function classify(input: ClassifyInput): Classification {
  return explain(input).classification;
}

export function explain(input: ClassifyInput): Explained {
  const judged = judge(input);
  const step = pageStep(input);
  return step === null
    ? { classification: { kind: judged.kind, userStep: judged.userStep }, stepField: judged.userStep === null ? null : judged.field }
    : { classification: { kind: judged.kind, userStep: step }, stepField: null };
}

export function isFieldStep(classification: Classification): boolean {
  return classification.kind === "input" && classification.userStep !== null && FIELD_STEPS.has(classification.userStep);
}

function judge(input: ClassifyInput): Judged {
  const { action } = input;
  if ("click" in action) {
    return activation(input, false);
  }
  if ("click_point" in action) {
    return pointing(input);
  }
  if ("type" in action) {
    return typing(input, action.type.text);
  }
  if ("type_focus" in action) {
    return typingLines(input, action.type_focus.text);
  }
  if ("press_chord" in action) {
    return action.press_chord.key === "Shift+Enter" ? enter(input) : free("interact");
  }
  if ("select" in action) {
    return typing(input, "");
  }
  if ("press_key" in action) {
    switch (action.press_key.key) {
      case "Enter":
        return enter(input);
      case "Backspace":
      case "Delete":
        return typing(input, "");
      default:
        return free("interact");
    }
  }
  if ("hover" in action) {
    return free("interact");
  }
  if ("wait" in action) {
    return free("read");
  }
  if ("dialog_respond" in action) {
    return action.dialog_respond.accept ? dialogAccept(input.dialogMessage ?? "") : free("interact");
  }
  if ("upload" in action) {
    return free("upload");
  }
  return free("navigate");
}

function pageStep(input: ClassifyInput): UserStep | null {
  const { action } = input;
  if ("close_tab" in action) {
    return null;
  }
  if ("navigate" in action && action.navigate.url !== null) {
    return protectedPage(action.navigate.url, input.sensitivePages);
  }
  const pages = [input.pageUrl, input.frameUrl];
  if (("click" in action || "navigate" in action) && input.destinationUrl !== null) {
    pages.push(input.destinationUrl);
  }
  for (const url of pages) {
    const step = protectedPage(url, input.sensitivePages);
    if (step !== null) {
      return step;
    }
  }
  return isCaptchaFrame(input.frameUrl) ? "captcha" : null;
}

function activation(input: ClassifyInput, byEnter: boolean): Judged {
  const { target, form } = input;
  const labels =
    byEnter && form?.defaultButtonName != null
      ? [form.defaultButtonName]
      : [target?.name ?? "", target?.description ?? "", target?.text ?? ""];
  const says = (vocabulary: Vocabulary): boolean => labels.some((label) => mentions(label, vocabulary));
  if (says("showPassword")) {
    return step("interact", "show_password");
  }
  if (says("captcha")) {
    return step("interact", "captcha");
  }
  if (says("grant")) {
    return step("submit", "grant");
  }
  if (says("pay")) {
    return step("submit", "payment");
  }
  const submits = byEnter || target?.submitsForm === true;
  if (isConsentPage(input, submits) && (submits || says("affirm"))) {
    return step("submit", "grant");
  }
  if ((says("affirm") || says("submit")) && AMOUNT.test(input.nearbyText)) {
    return step("submit", "payment");
  }
  const formStep = submits && form !== null ? formFieldStep(form) : null;
  if (formStep !== null) {
    return step("submit", formStep.step, formStep.field);
  }
  if (says("delete") || (!byEnter && DESTRUCTIVE_ATTRIBUTE.test(target?.attributes ?? ""))) {
    return free("delete");
  }
  if ((submits && form?.search !== true) || (says("submit") && !says("cookie"))) {
    return free("submit");
  }
  return free(navigatesAway(input) ? "navigate" : "interact");
}

function enter(input: ClassifyInput): Judged {
  const { target, form } = input;
  if (target !== null && fieldStep(target) !== null) {
    return typing(input, "");
  }
  if (form !== null || isTextField(target)) {
    return activation(input, true);
  }
  return target === null ? free("interact") : activation(input, false);
}

function typing(input: ClassifyInput, text: string): Judged {
  const { target, form } = input;
  const own = target === null ? null : fieldStep(target);
  if (own !== null) {
    return step("input", own, target?.name ?? null);
  }
  const password = signInPassword(target, form);
  if (password !== null) {
    return step("input", "password", password.name);
  }
  if (holdsCardNumber(text)) {
    return step("input", "payment");
  }
  return free("input");
}

function pointing(input: ClassifyInput): Judged {
  const own = input.target === null ? null : fieldStep(input.target);
  return own === null ? activation(input, false) : step("input", own, input.target?.name ?? null);
}

function signInPassword(target: TargetNode | null, form: FormContext | null): FormField | null {
  const password = form?.fields.find((field) => field.visible && isPasswordInput(field)) ?? null;
  if (form === null || password === null) {
    return null;
  }
  const textFields = form.fields.filter((field) => field.visible && field.textEntry && fieldStep(field) === null).length;
  return textFields <= MAX_SIGN_IN_TEXT_FIELDS || (target !== null && namesAccount(target)) ? password : null;
}

function isPasswordInput(field: FieldFacts): boolean {
  const tokens = autofillTokens(field);
  return field.wasPassword || field.inputType?.toLowerCase() === "password" || tokens.includes("current-password") || tokens.includes("new-password");
}

function namesAccount(target: TargetNode): boolean {
  return target.inputType?.toLowerCase() === "email" || autofillTokens(target).some((token) => ACCOUNT_AUTOFILL.has(token));
}

function autofillTokens(field: FieldFacts): string[] {
  return (field.autocomplete ?? "").toLowerCase().split(/\s+/);
}

function typingLines(input: ClassifyInput, text: string): Judged {
  const typed = typing(input, text);
  const entered = text.includes("\n") ? enter(input) : null;
  const weightier = entered !== null && typed.userStep === null && (entered.userStep !== null || HEAVIER_THAN_INPUT.has(entered.kind));
  return weightier ? entered : typed;
}

function dialogAccept(message: string): Judged {
  if (mentions(message, "pay")) {
    return step("submit", "payment");
  }
  if (mentions(message, "grant")) {
    return step("submit", "grant");
  }
  return free(mentions(message, "delete") ? "delete" : "submit");
}

function free(kind: ActionKind): Judged {
  return { kind, userStep: null, field: null };
}

function step(kind: ActionKind, userStep: UserStep, field: string | null = null): Judged {
  return { kind, userStep, field };
}

function isConsentPage(input: ClassifyInput, submits: boolean): boolean {
  const urls = [input.pageUrl, input.frameUrl];
  if (submits && input.form?.actionUrl != null) {
    urls.push(input.form.actionUrl);
  }
  return urls.some((url) => CONSENT_PATH.test(pathOf(url)));
}

function formFieldStep(form: FormContext): { step: UserStep; field: string } | null {
  let found: { step: UserStep; field: string } | null = null;
  for (const field of form.fields) {
    const own: UserStep | null = found === null ? fieldStep(field) : null;
    found = own === null ? found : { step: own, field: field.name };
  }
  return found;
}

export function fieldStep(field: FieldFacts): UserStep | null {
  const tokens = autofillTokens(field);
  const words = `${field.name} ${field.attributes.replace(/(\p{Ll})(\p{Lu})/gu, "$1 $2")}`;
  if (
    field.wasPassword ||
    field.inputType?.toLowerCase() === "password" ||
    tokens.includes("current-password") ||
    tokens.includes("new-password") ||
    mentions(words, "passwordField")
  ) {
    return "password";
  }
  if (tokens.includes("one-time-code") || mentions(words, "oneTimeCodeField")) {
    return "one_time_code";
  }
  if (tokens.some((token) => token.startsWith("cc-")) || mentions(words, "cardField")) {
    return "payment";
  }
  return null;
}

function isTextField(target: TargetNode | null): boolean {
  if (target === null) {
    return false;
  }
  const tag = target.tag.toLowerCase();
  return (
    holdsText(tag, target.inputType) ||
    target.role === "textbox" ||
    target.role === "searchbox" ||
    target.role === "combobox"
  );
}

function navigatesAway(input: ClassifyInput): boolean {
  if (input.destinationUrl === null) {
    return false;
  }
  const destination = parseUrl(input.destinationUrl);
  const page = parseUrl(input.frameUrl);
  if (destination === null || page === null || (destination.protocol !== "https:" && destination.protocol !== "http:")) {
    return false;
  }
  destination.hash = "";
  page.hash = "";
  return destination.href !== page.href;
}

export function holdsText(tag: string, inputType: string | null): boolean {
  const name = tag.toLowerCase();
  return name === "textarea" || (name === "input" && TEXT_INPUT_TYPES.has((inputType ?? "text").toLowerCase()));
}

export function holdsCardNumber(text: string): boolean {
  return [...text.matchAll(CARD_DIGITS)].some((match) => luhn(match[0].replace(/\D/g, "")));
}

function luhn(digits: string): boolean {
  let sum = 0;
  for (let i = 0; i < digits.length; i += 1) {
    let digit = Number(digits[digits.length - 1 - i]);
    if (i % 2 === 1) {
      digit *= 2;
      if (digit > 9) {
        digit -= 9;
      }
    }
    sum += digit;
  }
  return sum % 10 === 0;
}

function pathOf(url: string): string {
  return parseUrl(url)?.pathname ?? "";
}
