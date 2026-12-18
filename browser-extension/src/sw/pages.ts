import { parseUrl } from "./origin.ts";
import type { UserStep } from "./protocol.ts";

interface PageRule {
  host: string;
  path: string;
}

const ANY_HOST = "*";

const CREDENTIAL_PAGES: readonly PageRule[] = [
  { host: ANY_HOST, path: "*/-/user_settings/*" },
  { host: ANY_HOST, path: "*/-/profile/*" },
  { host: ANY_HOST, path: "*/oauth/authorize" },
  { host: ANY_HOST, path: "*/-/settings/access_tokens*" },
  { host: ANY_HOST, path: "*/-/settings/ci_cd*" },
  { host: ANY_HOST, path: "*/-/settings/repository*" },
  { host: "github.com", path: "/*/*/settings/secrets/*" },
  { host: "github.com", path: "/*/*/settings/keys*" },
  { host: "id.atlassian.com", path: "/manage-profile/security/api-tokens*" },
  { host: "github.com", path: "/settings/*" },
  { host: "github.com", path: "/organizations/*/settings/*" },
  { host: "auth.atlassian.com", path: "/authorize" },
  { host: "dev.azure.com", path: "*/_usersSettings/*" },
  { host: "*.visualstudio.com", path: "*/_usersSettings/*" },
];

const CAPTCHA_FRAMES: readonly PageRule[] = [
  { host: "www.google.com", path: "/recaptcha/*" },
  { host: "recaptcha.google.com", path: "/recaptcha/*" },
  { host: "www.recaptcha.net", path: "/recaptcha/*" },
  { host: "*.hcaptcha.com", path: "" },
  { host: "challenges.cloudflare.com", path: "" },
];

export function protectedPage(url: string, sensitivePages: readonly string[]): UserStep | null {
  const page = pageParts(url);
  if (page === null) {
    return null;
  }
  if (CREDENTIAL_PAGES.some((rule) => matches(rule, page))) {
    return "credential_page";
  }
  return sensitivePages.some((pattern) => matches(ruleOf(pattern), page)) ? "sensitive_page" : null;
}

export function isCaptchaFrame(url: string): boolean {
  const page = pageParts(url);
  return page !== null && CAPTCHA_FRAMES.some((rule) => matches(rule, page));
}

function pageParts(url: string): PageRule | null {
  const parsed = parseUrl(url);
  if (parsed === null || (parsed.protocol !== "https:" && parsed.protocol !== "http:")) {
    return null;
  }
  return { host: parsed.hostname.toLowerCase().replace(/\.$/, ""), path: normalisedPath(parsed.pathname) };
}

function normalisedPath(path: string): string {
  return withoutTrailingSlash(percentDecoded(path).replace(/\/{2,}/g, "/").toLowerCase());
}

function percentDecoded(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

function withoutTrailingSlash(path: string): string {
  return path.length > 1 && path.endsWith("/") ? path.slice(0, -1) : path;
}

function ruleOf(pattern: string): PageRule {
  const slash = pattern.indexOf("/");
  return slash === -1 ? { host: pattern, path: "" } : { host: pattern.slice(0, slash), path: pattern.slice(slash) };
}

function matches(rule: PageRule, page: PageRule): boolean {
  return hostMatches(rule.host, page.host) && pathMatches(rule.path, page.path);
}

function hostMatches(pattern: string, host: string): boolean {
  if (pattern === ANY_HOST) {
    return true;
  }
  if (pattern.startsWith("*.")) {
    const domain = pattern.slice(2);
    return host === domain || host.endsWith(`.${domain}`);
  }
  return host === pattern;
}

function pathMatches(pattern: string, path: string): boolean {
  const glob = normalisedPath(pattern);
  if (glob === "" || glob === "/") {
    return true;
  }
  return globRegex(glob).test(path) || (glob.endsWith("/*") && globRegex(glob.slice(0, -2)).test(path));
}

function globRegex(glob: string): RegExp {
  const body = glob
    .split("*")
    .map((part) => part.replace(/[.+?^${}()|[\]\\]/g, "\\$&"))
    .join(".*");
  return new RegExp(`^${body}$`);
}
