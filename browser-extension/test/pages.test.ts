import assert from "node:assert/strict";
import { test } from "node:test";
import { isCaptchaFrame, protectedPage } from "../src/sw/pages.ts";

const CREDENTIAL_PAGES: [url: string, source: string][] = [
  [
    "https://gitlab.speednet.pl/-/user_settings/personal_access_tokens",
    "https://docs.gitlab.com/user/profile/personal_access_tokens/",
  ],
  [
    "https://gitlab.example.com/-/user_settings/personal_access_tokens?name=Example+Access+token&scopes=api",
    "https://docs.gitlab.com/user/profile/personal_access_tokens/",
  ],
  ["https://gitlab.example.com/-/user_settings/ssh_keys", "https://docs.gitlab.com/development/authentication/"],
  ["https://git.example.org/gitlab/-/user_settings/applications", "https://docs.gitlab.com/integration/oauth_provider/"],
  ["https://gitlab.example.com/-/profile/two_factor_auth", "https://docs.gitlab.com/security/two_factor_authentication/"],
  ["https://gitlab.example.com/oauth/authorize?client_id=x", "https://docs.gitlab.com/api/oauth2/"],
  [
    "https://github.com/settings/personal-access-tokens/new",
    "https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens",
  ],
  [
    "https://github.com/settings/applications/new",
    "https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps",
  ],
  [
    "https://github.com/settings/connections/applications/abc",
    "https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps",
  ],
  ["https://github.com/settings/apps/new", "https://docs.github.com/en/apps/sharing-github-apps/registering-a-github-app-from-a-manifest"],
  [
    "https://github.com/organizations/speednet/settings/apps/new",
    "https://docs.github.com/en/apps/sharing-github-apps/registering-a-github-app-from-a-manifest",
  ],
  [
    "https://github.com/login/oauth/authorize?client_id=x",
    "https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps",
  ],
  ["https://auth.atlassian.com/authorize?audience=api.atlassian.com", "https://developer.atlassian.com/cloud/jira/platform/oauth-2-3lo-apps/"],
  ["https://dev.azure.com/speednet/_usersSettings/tokens", "https://learn.microsoft.com/en-us/vcpkg/reference/binarycaching"],
  [
    "https://gitlab.example.com/group/project/-/settings/access_tokens",
    "https://gitlab.com/gitlab-org/gitlab/-/raw/master/config/routes/project.rb",
  ],
  ["https://gitlab.example.com/groups/team/-/settings/access_tokens", "https://gitlab.com/gitlab-org/gitlab/-/raw/master/config/routes/group.rb"],
  ["https://gitlab.example.com/group/project/-/settings/ci_cd", "https://gitlab.com/gitlab-org/gitlab/-/raw/master/config/routes/project.rb"],
  ["https://gitlab.example.com/group/project/-/settings/repository", "https://gitlab.com/gitlab-org/gitlab/-/raw/master/config/routes/project.rb"],
  [
    "https://id.atlassian.com/manage-profile/security/api-tokens",
    "https://support.atlassian.com/atlassian-account/docs/manage-api-tokens-for-your-atlassian-account/",
  ],
  [
    "https://github.com/speednet/repo/settings/secrets/actions",
    "https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets",
  ],
  [
    "https://github.com/speednet/repo/settings/keys",
    "https://docs.github.com/en/authentication/connecting-to-github-with-ssh/managing-deploy-keys",
  ],
  [
    "https://speednet.visualstudio.com/_usersSettings/tokens",
    "https://learn.microsoft.com/en-us/azure/devops/repos/git/use-ssh-keys-to-authenticate",
  ],
];

test("the built-in credential pages match the paths their services document, on any GitLab host", () => {
  for (const [url, source] of CREDENTIAL_PAGES) {
    assert.equal(protectedPage(url, []), "credential_page", `${url} (${source})`);
  }
});

test("a credential path survives case, encoding, doubled slashes and a trailing slash", () => {
  for (const url of [
    "https://GitLab.example.com/-/User_Settings/Personal_Access_Tokens",
    "https://gitlab.example.com/-/user%5Fsettings/personal_access_tokens",
    "https://gitlab.example.com//-//user_settings/ssh_keys/",
    "https://gitlab.example.com./-/user_settings/ssh_keys",
    "https://github.com/settings",
    "https://github.com/settings/",
  ]) {
    assert.equal(protectedPage(url, []), "credential_page", url);
  }
});

test("ordinary pages of the same services are not credential pages", () => {
  for (const url of [
    "https://gitlab.example.com/group/project/-/merge_requests/12",
    "https://gitlab.example.com/-/user_settingsx",
    "https://github.com/speednet/repo/pull/3",
    "https://github.com/settingsx",
    "https://speednet.atlassian.net/browse/SPEED-1",
    "https://dev.azure.com/speednet/project/_workitems",
    "not a url",
    "chrome://settings/",
  ]) {
    assert.equal(protectedPage(url, []), null, url);
  }
});

test("a sensitive page pattern matches its host, its subdomains for a wildcard and its path with * across segments", () => {
  const patterns = ["gitlab.example.com/-/admin/*", "*.bank.example", "jira.example.com/secure/admin/*.jspa", "wiki.example.com/"];
  const cases: [string, boolean][] = [
    ["https://gitlab.example.com/-/admin", true],
    ["https://gitlab.example.com/-/admin/users/1/edit", true],
    ["https://gitlab.example.com:8443/-/admin/users", true],
    ["http://gitlab.example.com/-/admin/users", true],
    ["https://gitlab.example.com/-/administrator", false],
    ["https://other.example.com/-/admin/users", false],
    ["https://bank.example/anything", true],
    ["https://online.bank.example/", true],
    ["https://notbank.example/", false],
    ["https://jira.example.com/secure/admin/ViewUsers.jspa", true],
    ["https://jira.example.com/secure/admin/sub/Edit.jspa", true],
    ["https://jira.example.com/secure/admin/ViewUsers.jsp", false],
    ["https://wiki.example.com/display/X", true],
  ];
  for (const [url, sensitive] of cases) {
    assert.equal(protectedPage(url, patterns), sensitive ? "sensitive_page" : null, url);
  }
});

test("a pattern is percent-decoded the same way as the path", () => {
  assert.equal(protectedPage("https://a.example/%C5%82%C3%B3d%C5%BA/x", ["a.example/%C5%82*"]), "sensitive_page");
  assert.equal(protectedPage("https://a.example/łódź", ["a.example/%C5%82*"]), "sensitive_page");
  assert.equal(protectedPage("https://a.example/_x", ["a.example/%5Fx"]), "sensitive_page");
  assert.equal(protectedPage("https://a.example/ab", ["a.example/%C5%82*"]), null);
});

test("a pattern without a path covers the whole host and an exact path also takes a trailing slash", () => {
  assert.equal(protectedPage("https://a.example/x/y", ["a.example"]), "sensitive_page");
  assert.equal(protectedPage("https://a.example/admin/", ["a.example/admin"]), "sensitive_page");
  assert.equal(protectedPage("https://a.example/admin/x", ["a.example/admin"]), null);
});

test("a credential page wins over a sensitive page", () => {
  assert.equal(protectedPage("https://github.com/settings/tokens", ["github.com"]), "credential_page");
});

test("CAPTCHA frames are the hosts the providers document for frame-src", () => {
  const frames: [string, boolean, string][] = [
    ["https://www.google.com/recaptcha/api2/anchor?k=x", true, "https://developers.google.com/recaptcha/docs/faq"],
    ["https://recaptcha.google.com/recaptcha/api2/bframe", true, "https://developers.google.com/recaptcha/docs/faq"],
    ["https://www.recaptcha.net/recaptcha/api2/anchor", true, "https://developers.google.com/recaptcha/docs/faq"],
    ["https://newassets.hcaptcha.com/captcha/v1/x/static/hcaptcha.html", true, "https://docs.hcaptcha.com/"],
    ["https://hcaptcha.com/x", true, "https://docs.hcaptcha.com/"],
    ["https://challenges.cloudflare.com/cdn-cgi/challenge-platform/x", true, "https://developers.cloudflare.com/turnstile/reference/content-security-policy/"],
    ["https://www.google.com/search?q=recaptcha", false, ""],
    ["https://example.com/recaptcha/", false, ""],
  ];
  for (const [url, captcha, source] of frames) {
    assert.equal(isCaptchaFrame(url), captcha, `${url} ${source}`);
  }
});
