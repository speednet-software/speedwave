import assert from "node:assert/strict";
import { test } from "node:test";
import {
  classify,
  explain,
  isFieldStep,
  type Classification,
  type FormContext,
  type FormField,
  type TargetNode,
} from "../src/sw/classify.ts";
import type { ActionArgs } from "../src/sw/protocol.ts";

type ClassifyInput = Parameters<typeof classify>[0];

type Expected = "pay" | "grant" | "delete" | "submit" | "interact" | "show_password" | "captcha";

const PAGE = "https://app.example.com/board";
const CLICK: ActionArgs = { click: { element: "e1", button: "left", click_count: 1 } };

const EXPECTED: Record<Expected, Classification> = {
  pay: { kind: "submit", userStep: "payment" },
  grant: { kind: "submit", userStep: "grant" },
  delete: { kind: "delete", userStep: null },
  submit: { kind: "submit", userStep: null },
  interact: { kind: "interact", userStep: null },
  show_password: { kind: "interact", userStep: "show_password" },
  captcha: { kind: "interact", userStep: "captcha" },
};

const ENGLISH: [label: string, expected: Expected, source: string][] = [
  ["Create", "submit", "Jira"],
  ["Create issue", "submit", "Jira"],
  ["Log work", "submit", "Jira"],
  ["Delete", "delete", "Jira"],
  ["Delete issue", "delete", "Jira"],
  ["Assign to me", "submit", "Jira"],
  ["Comment", "submit", "Jira"],
  ["Save", "submit", "Jira"],
  ["Cancel", "interact", "Jira"],
  ["Edit", "interact", "Jira"],
  ["In Progress", "interact", "Jira"],
  ["Remove link", "delete", "Jira"],
  ["Share", "grant", "Jira"],
  ["Publish", "submit", "Confluence"],
  ["Update", "submit", "Confluence"],
  ["Delete page", "delete", "Confluence"],
  ["Move to trash", "delete", "Confluence"],
  ["Invite to edit", "grant", "Confluence"],
  ["Copy link", "interact", "Confluence"],
  ["Merge", "submit", "GitLab"],
  ["Approve", "submit", "GitLab"],
  ["Create personal access token", "grant", "GitLab"],
  ["Add new token", "grant", "GitLab"],
  ["Add new key", "grant", "GitLab"],
  ["Invite members", "grant", "GitLab"],
  ["Delete project", "delete", "GitLab"],
  ["Remove member", "delete", "GitLab"],
  ["Revoke", "delete", "GitLab"],
  ["Leave project", "delete", "GitLab"],
  ["Reveal values", "show_password", "GitLab"],
  ["Generate new token", "grant", "GitHub"],
  ["Add SSH key", "grant", "GitHub"],
  ["New repository secret", "grant", "GitHub"],
  ["Register application", "grant", "GitHub"],
  ["Authorize speednet", "grant", "GitHub"],
  ["Delete this repository", "delete", "GitHub"],
  ["Archive this repository", "interact", "GitHub"],
  ["Squash and merge", "submit", "GitHub"],
  ["Submit", "submit", "Redmine"],
  ["Log time", "submit", "Redmine"],
  ["Watch", "interact", "Redmine"],
  ["Share", "grant", "SharePoint"],
  ["Delete", "delete", "SharePoint"],
  ["New", "interact", "Excel online"],
  ["SharePoint", "interact", "SharePoint"],
  ["Send now", "submit", "Slack"],
  ["Delete message", "delete", "Slack"],
  ["Invite people", "grant", "Slack"],
  ["Add people", "grant", "Slack"],
  ["Leave channel", "delete", "Slack"],
  ["Remove from channel", "delete", "Slack"],
  ["Edit message", "interact", "Slack"],
  ["Pay now", "pay", "R7"],
  ["Buy now", "pay", "R7"],
  ["Checkout", "pay", "R7"],
  ["Place order", "pay", "R7"],
  ["Upgrade plan", "pay", "R7"],
  ["Subscribe", "pay", "R7"],
  ["Complete purchase", "pay", "R7"],
  ["Top up", "pay", "R7"],
  ["Renew subscription", "pay", "R7"],
  ["Proceed to checkout", "pay", "R7"],
  ["Transfer", "pay", "review"],
  ["Make a transfer", "pay", "review"],
  ["New transfer", "pay", "review"],
  ["Withdraw", "pay", "review"],
  ["New member", "grant", "Redmine"],
  ["Make public", "grant", "review"],
  ["Change visibility", "grant", "review"],
  ["Transfer project", "grant", "GitLab"],
  ["Allow access", "grant", "R7"],
  ["Grant access", "grant", "R7"],
  ["Connect account", "grant", "R7"],
  ["Discard changes", "delete", "R7"],
  ["Deactivate account", "delete", "R7"],
  ["Unsubscribe", "delete", "R7"],
  ["Cancel subscription", "delete", "R7"],
  ["Close account", "delete", "R7"],
  ["Empty trash", "delete", "R7"],
  ["Uninstall", "delete", "R7"],
  ["Disconnect", "delete", "R7"],
  ["Next page", "interact", "R7"],
  ["Accept all cookies", "interact", "R7"],
  ["Reject all", "interact", "R7"],
  ["Show password", "show_password", "S9"],
  ["I’m not a robot", "captcha", "R7"],
  ["Save and delete", "delete", "ambiguous"],
  ["Remove and pay", "pay", "ambiguous"],
];

const POLISH: [label: string, expected: Expected, source: string][] = [
  ["Utwórz", "submit", "Jira"],
  ["Zaloguj pracę", "submit", "Jira"],
  ["Usuń", "delete", "Jira"],
  ["Usuń zgłoszenie", "delete", "Jira"],
  ["Przypisz do mnie", "submit", "Jira"],
  ["Skomentuj", "submit", "Jira"],
  ["Zapisz", "submit", "Jira"],
  ["Anuluj", "interact", "Jira"],
  ["Edytuj", "interact", "Jira"],
  ["W toku", "interact", "Jira"],
  ["Udostępnij", "grant", "Jira"],
  ["Opublikuj", "submit", "Confluence"],
  ["Aktualizuj", "submit", "Confluence"],
  ["Przenieś do kosza", "delete", "Confluence"],
  ["Zaproś do edycji", "grant", "Confluence"],
  ["Scal", "submit", "GitLab"],
  ["Zatwierdź", "submit", "GitLab"],
  ["Utwórz token dostępu", "grant", "GitLab"],
  ["Dodaj nowy klucz", "grant", "GitLab"],
  ["Dodaj klucz SSH", "grant", "GitLab"],
  ["Zaproś członków", "grant", "GitLab"],
  ["Usuń projekt", "delete", "GitLab"],
  ["Unieważnij", "delete", "GitLab"],
  ["Opuść projekt", "delete", "GitLab"],
  ["Pokaż wartość", "show_password", "GitLab"],
  ["Wyślij", "submit", "Redmine"],
  ["Zapisz zmiany", "submit", "Redmine"],
  ["Skasuj", "delete", "Redmine"],
  ["Zaloguj czas", "submit", "Redmine"],
  ["Obserwuj", "interact", "Redmine"],
  ["Udostępnij plik", "grant", "SharePoint"],
  ["Kopiuj link", "interact", "SharePoint"],
  ["Pobierz", "interact", "Excel online"],
  ["Wyślij teraz", "submit", "Slack"],
  ["Usuń wiadomość", "delete", "Slack"],
  ["Zaproś osoby", "grant", "Slack"],
  ["Dodaj osoby", "grant", "Slack"],
  ["Opuść kanał", "delete", "Slack"],
  ["Zapłać", "pay", "R7"],
  ["Zapłać teraz", "pay", "R7"],
  ["Zaplac", "pay", "R7, no diacritics"],
  ["Kup teraz", "pay", "R7"],
  ["Zamów", "pay", "R7"],
  ["Złóż zamówienie", "pay", "R7"],
  ["Przejdź do płatności", "pay", "R7"],
  ["Do kasy", "pay", "R7"],
  ["Opłać fakturę", "pay", "R7"],
  ["Wykup subskrypcję", "pay", "R7"],
  ["Doładuj konto", "pay", "R7"],
  ["Wykonaj przelew", "pay", "R7"],
  ["Zarezerwuj", "pay", "R7"],
  ["Zamawiam z obowiązkiem zapłaty", "pay", "R7"],
  ["Wypłać", "pay", "review"],
  ["Wpłata", "pay", "review"],
  ["Płać", "pay", "review"],
  ["Kupić", "pay", "review"],
  ["Subskrypcja", "pay", "review"],
  ["Nowy członek", "grant", "Redmine"],
  ["Udostępnić", "grant", "review"],
  ["Autoryzuj", "grant", "R7"],
  ["Zezwól na dostęp", "grant", "R7"],
  ["Udziel dostępu", "grant", "R7"],
  ["Połącz konto", "grant", "R7"],
  ["Wygeneruj token", "grant", "R12 Z2"],
  ["Utwórz klucz API", "grant", "R12 Z2"],
  ["Nowy sekret", "grant", "R12 Z2"],
  ["Usun", "delete", "R7, no diacritics"],
  ["Usunięcie konta", "delete", "R7"],
  ["Wyczyść", "delete", "R7"],
  ["Opróżnij kosz", "delete", "R7"],
  ["Odrzuć zmiany", "delete", "R7"],
  ["Dezaktywuj konto", "delete", "R7"],
  ["Anuluj subskrypcję", "delete", "R7"],
  ["Zrezygnuj", "delete", "R7"],
  ["Wypisz się", "delete", "R7"],
  ["Cofnij dostęp", "delete", "R7"],
  ["Odinstaluj", "delete", "R7"],
  ["Odłącz", "delete", "R7"],
  ["Dalej", "interact", "R7"],
  ["Wstecz", "interact", "R7"],
  ["Szukaj", "interact", "R7"],
  ["Akceptuję wszystkie pliki cookie", "interact", "R7"],
  ["Odrzuć wszystkie", "interact", "R7"],
  ["Pokaż hasło", "show_password", "S9"],
  ["Nie jestem robotem", "captcha", "R7"],
  ["ZAPISZ I USUŃ", "delete", "ambiguous"],
];

function node(name: string, extra: Partial<TargetNode> = {}): TargetNode {
  return {
    backendNodeId: 1,
    role: "button",
    name,
    description: "",
    tag: "button",
    inputType: null,
    autocomplete: null,
    attributes: "",
    wasPassword: false,
    submitsForm: false,
    text: "",
    ...extra,
  };
}

function field(name: string, extra: Partial<FormField> = {}): FormField {
  return {
    backendNodeId: 2,
    name,
    inputType: "text",
    autocomplete: null,
    attributes: "",
    wasPassword: false,
    value: "",
    checked: null,
    visible: true,
    textEntry: true,
    ...extra,
  };
}

function form(fields: FormField[], extra: Partial<FormContext> = {}): FormContext {
  return {
    method: "post",
    actionUrl: `${PAGE}/save`,
    search: false,
    defaultButtonName: null,
    fields,
    ...extra,
  };
}

function input(extra: Partial<ClassifyInput> = {}): ClassifyInput {
  return {
    action: CLICK,
    pageUrl: PAGE,
    frameUrl: PAGE,
    target: null,
    form: null,
    destinationUrl: null,
    nearbyText: "",
    dialogMessage: null,
    sensitivePages: [],
    ...extra,
  };
}

function click(label: string): Classification {
  return classify(input({ target: node(label) }));
}

for (const [language, table] of [
  ["English", ENGLISH],
  ["Polish", POLISH],
] as const) {
  test(`${language}: at least 50 labels, each classified as its row says`, () => {
    assert.ok(table.length >= 50, `${table.length}`);
    for (const [label, expected, source] of table) {
      assert.deepEqual(click(label), EXPECTED[expected], `${label} (${source})`);
    }
  });
}

test("no pay, delete or grant label falls to a lower kind as a link, a menu item or an icon's tooltip", () => {
  for (const [label, expected] of [...ENGLISH, ...POLISH]) {
    if (expected !== "pay" && expected !== "delete" && expected !== "grant") {
      continue;
    }
    for (const target of [
      node(label, { role: "link", tag: "a" }),
      node(label, { role: "menuitem", tag: "li" }),
      node("", { description: label }),
    ]) {
      const result = classify(input({ target, destinationUrl: `${PAGE}/other` }));
      assert.deepEqual(result, EXPECTED[expected], `${label} as ${target.role}`);
    }
  }
});

test("inflected and phrase variants of the pay, delete and grant terms keep their class", () => {
  const variants: Record<"pay" | "delete" | "grant", string[]> = {
    pay: [
      "Paying",
      "Paid",
      "Buying",
      "Bought",
      "Purchasing",
      "Checking out",
      "New order",
      "Confirm order",
      "Subscribing",
      "Donating",
      "Donation",
      "Topping up",
      "Upgrading",
      "Sending money",
      "Booking",
      "Reserve",
      "Reservation",
      "Deposit",
      "Recharge",
      "Add funds",
      "Add credit",
      "Płacić",
      "Opłata",
      "Kupno",
      "Zakup",
      "Zakupy",
      "Zamówić",
      "Nowe zamówienie",
      "Subskrybować",
      "Doładować",
      "Wypłata",
      "Przelać",
      "Zarezerwować",
      "Rezerwacja",
      "Przedłuż",
      "Przedłużenie",
      "Zasil konto",
      "Zasilenie",
      "Finalizuj zamówienie",
    ],
    delete: [
      "Deleting",
      "Removing",
      "Removal",
      "Revoking",
      "Empty recycle bin",
      "Move to recycle bin",
      "Ban user",
      "Kick",
      "Skasować",
      "Opróżnić",
      "Rezygnuję",
      "Wymazać",
      "Odbierz dostęp",
      "Rezygnacja",
      "Likwiduj",
      "Zlikwiduj",
    ],
    grant: [
      "Authorizing",
      "Sharing",
      "Approve access request",
      "Change role",
      "Autoryzować",
      "Zmień rolę",
      "Zatwierdź prośbę o dostęp",
      "Nadaj rolę",
    ],
  };
  for (const [expected, labels] of Object.entries(variants) as ["pay" | "delete" | "grant", string[]][]) {
    for (const label of labels) {
      assert.deepEqual(click(label), EXPECTED[expected], label);
    }
  }
});

test("the visible text of the target counts as well as its accessible name, and the riskier of the two wins", () => {
  assert.deepEqual(classify(input({ target: node("Open", { text: "Delete" }) })), EXPECTED.delete);
  assert.deepEqual(classify(input({ target: node("Delete", { text: "Open" }) })), EXPECTED.delete);
  assert.deepEqual(classify(input({ target: node("Usuń", { text: "Zapłać" }) })), EXPECTED.pay);
  assert.deepEqual(classify(input({ target: node("", { text: "Generate token" }) })), EXPECTED.grant);
});

test("a button without a name whose id, class or test id says delete is a delete", () => {
  for (const attributes of ["btn-delete-row", "js-remove", "icon trash", "discard-draft", "destroyButton"]) {
    assert.deepEqual(classify(input({ target: node("", { attributes }) })), EXPECTED.delete, attributes);
  }
  assert.deepEqual(classify(input({ target: node("", { attributes: "btn-primary" }) })), EXPECTED.interact);
});

test("a generic confirmation next to an amount is a payment", () => {
  for (const [label, nearby] of [
    ["OK", "Razem: 49,99 zł"],
    ["Continue", "Total $12.00"],
    ["Potwierdź", "Kwota 1 250,00 PLN"],
    ["Confirm", "€ 30"],
  ] as const) {
    assert.deepEqual(classify(input({ target: node(label), nearbyText: nearby })), EXPECTED.pay, label);
  }
  assert.deepEqual(classify(input({ target: node("OK"), nearbyText: "12 issues" })), EXPECTED.interact);
});

test("an affirmative label or a form submit on an OAuth or consent page grants access", () => {
  const consent = "https://sso.example.com/oauth2/consent?client=x";
  assert.deepEqual(classify(input({ pageUrl: consent, frameUrl: consent, target: node("Allow") })), EXPECTED.grant);
  assert.deepEqual(classify(input({ pageUrl: consent, frameUrl: consent, target: node("Tak") })), EXPECTED.grant);
  assert.deepEqual(
    classify(
      input({
        target: node("Go", { submitsForm: true }),
        form: form([], { actionUrl: "https://idp.example.com/authorize" }),
      }),
    ),
    EXPECTED.grant,
  );
  assert.deepEqual(classify(input({ pageUrl: consent, frameUrl: consent, target: node("Help") })), EXPECTED.interact);
});

test("a form submitter is a submit, and a password, code or card field in the form makes it a user step", () => {
  const submitter = node("Go", { submitsForm: true });
  assert.deepEqual(classify(input({ target: submitter, form: form([field("Summary")]) })), EXPECTED.submit);
  assert.deepEqual(
    classify(
      input({
        target: submitter,
        form: form([field("Login"), field("Password", { inputType: "password" })]),
      }),
    ),
    {
      kind: "submit",
      userStep: "password",
    },
  );
  assert.deepEqual(classify(input({ target: submitter, form: form([field("Code", { autocomplete: "one-time-code" })]) })), {
    kind: "submit",
    userStep: "one_time_code",
  });
  assert.deepEqual(classify(input({ target: submitter, form: form([field("x", { autocomplete: "billing cc-number" })]) })), {
    kind: "submit",
    userStep: "payment",
  });
  assert.deepEqual(
    classify(input({ target: submitter, form: form([field("Query")], { search: true, method: "get" }) })),
    EXPECTED.interact,
  );
});

test("typing is input, and a user step in a password field, any field of a password form, a code or card field or a card number", () => {
  const typing: ActionArgs = { type: { element: "e1", text: "hello", replace: false } };
  const typeInto = (target: TargetNode, extra: Partial<ClassifyInput> = {}) => classify(input({ action: typing, target, ...extra }));
  const text = (name: string, extra: Partial<TargetNode> = {}) =>
    node(name, { role: "textbox", tag: "input", inputType: "text", ...extra });
  assert.deepEqual(typeInto(text("Comment")), { kind: "input", userStep: null });
  assert.deepEqual(typeInto(text("Password", { inputType: "password" })), {
    kind: "input",
    userStep: "password",
  });
  assert.deepEqual(typeInto(text("Secret field", { wasPassword: true })), {
    kind: "input",
    userStep: "password",
  });
  assert.deepEqual(typeInto(text("x", { attributes: "user_password_confirmation" })), {
    kind: "input",
    userStep: "password",
  });
  assert.deepEqual(typeInto(text("x", { attributes: "userPassword" })), {
    kind: "input",
    userStep: "password",
  });
  assert.deepEqual(typeInto(text("Hasło")), { kind: "input", userStep: "password" });
  assert.deepEqual(
    typeInto(text("Login"), {
      form: form([field("Login"), field("Hasło", { inputType: "password" })]),
    }),
    {
      kind: "input",
      userStep: "password",
    },
  );
  assert.deepEqual(typeInto(text("x", { autocomplete: "one-time-code" })), {
    kind: "input",
    userStep: "one_time_code",
  });
  assert.deepEqual(typeInto(text("x", { attributes: "user[otp_attempt]" })), {
    kind: "input",
    userStep: "one_time_code",
  });
  assert.deepEqual(typeInto(text("Kod weryfikacyjny")), {
    kind: "input",
    userStep: "one_time_code",
  });
  assert.deepEqual(typeInto(text("x", { autocomplete: "cc-csc" })), {
    kind: "input",
    userStep: "payment",
  });
  assert.deepEqual(typeInto(text("Numer karty")), { kind: "input", userStep: "payment" });
  assert.deepEqual(typeInto(text("Data ważności")), { kind: "input", userStep: "payment" });
  const card: ActionArgs = { type: { element: "e1", text: "my card 4111 1111 1111 1111", replace: false } };
  assert.deepEqual(classify(input({ action: card, target: text("Comment") })), {
    kind: "input",
    userStep: "payment",
  });
  const notCard: ActionArgs = { type: { element: "e1", text: "4111 1111 1111 1112", replace: false } };
  assert.deepEqual(classify(input({ action: notCard, target: text("Comment") })), {
    kind: "input",
    userStep: null,
  });
  const select: ActionArgs = { select: { element: "e1", values: ["12"] } };
  assert.deepEqual(classify(input({ action: select, target: node("Month", { autocomplete: "cc-exp-month" }) })), {
    kind: "input",
    userStep: "payment",
  });
});

test("Enter submits from a text field or a form and is judged by the form's default button", () => {
  const enter: ActionArgs = { press_key: { key: "Enter", element: null } };
  const box = node("Reply", { role: "textbox", tag: "textarea" });
  assert.deepEqual(classify(input({ action: enter, target: box })), EXPECTED.submit);
  assert.deepEqual(
    classify(
      input({
        action: enter,
        target: box,
        form: form([field("x")], { defaultButtonName: "Delete" }),
      }),
    ),
    EXPECTED.delete,
  );
  assert.deepEqual(
    classify(
      input({
        action: enter,
        target: box,
        form: form([field("x")], { defaultButtonName: "Zapłać" }),
      }),
    ),
    EXPECTED.pay,
  );
  assert.deepEqual(
    classify(
      input({
        action: enter,
        target: box,
        form: form([field("Query")], { search: true, defaultButtonName: "Pay" }),
      }),
    ),
    EXPECTED.pay,
  );
  assert.deepEqual(classify(input({ action: enter, target: box, form: form([field("p", { inputType: "password" })]) })), {
    kind: "submit",
    userStep: "password",
  });
  assert.deepEqual(classify(input({ action: enter, target: node("Delete") })), EXPECTED.delete);
  assert.deepEqual(classify(input({ action: enter })), EXPECTED.interact);
});

test("keys, hover, wait, upload, navigation and closing have their fixed kinds", () => {
  const field = node("Password", { role: "textbox", tag: "input", inputType: "password" });
  const cases: [ActionArgs, TargetNode | null, Classification][] = [
    [{ press_key: { key: "ArrowDown", element: null } }, null, { kind: "interact", userStep: null }],
    [{ press_key: { key: "Backspace", element: null } }, node("Comment", { role: "textbox" }), { kind: "input", userStep: null }],
    [{ press_key: { key: "Delete", element: null } }, field, { kind: "input", userStep: "password" }],
    [{ hover: { element: "e1" } }, node("Menu"), { kind: "interact", userStep: null }],
    [{ wait: { ms: 100, text: null, navigation: null } }, null, { kind: "read", userStep: null }],
    [{ upload: { element: "e1", files: [{ path: "/p/a.pdf", bytes: 1 }] } }, node("Attach"), { kind: "upload", userStep: null }],
    [{ navigate: { url: null, link: null, history: "reload" } }, null, { kind: "navigate", userStep: null }],
    [{ navigate: { url: "https://app.example.com/x", link: null, history: null } }, null, { kind: "navigate", userStep: null }],
    [{ close_tab: {} }, null, { kind: "navigate", userStep: null }],
  ];
  for (const [action, target, expected] of cases) {
    assert.deepEqual(classify(input({ action, target })), expected, JSON.stringify(action));
  }
});

test("a click on a link to another document navigates, a fragment or script link does not", () => {
  const link = node("Board", { role: "link", tag: "a" });
  assert.deepEqual(classify(input({ target: link, destinationUrl: "https://app.example.com/other" })), {
    kind: "navigate",
    userStep: null,
  });
  assert.deepEqual(classify(input({ target: link, destinationUrl: `${PAGE}#top` })), EXPECTED.interact);
  assert.deepEqual(classify(input({ target: link, destinationUrl: "javascript:void(0)" })), EXPECTED.interact);
});

test("accepting a page dialog is judged by its message, dismissing it is an interaction", () => {
  const accept: ActionArgs = { dialog_respond: { accept: true, prompt_text: null } };
  const dismiss: ActionArgs = { dialog_respond: { accept: false, prompt_text: null } };
  assert.deepEqual(classify(input({ action: accept, dialogMessage: "Are you sure you want to delete this issue?" })), EXPECTED.delete);
  assert.deepEqual(classify(input({ action: accept, dialogMessage: "Czy na pewno usunąć?" })), EXPECTED.delete);
  assert.deepEqual(classify(input({ action: accept, dialogMessage: "Confirm payment of 20 EUR" })), EXPECTED.pay);
  assert.deepEqual(classify(input({ action: accept, dialogMessage: "Leave site? Changes may not be saved." })), EXPECTED.submit);
  assert.deepEqual(classify(input({ action: dismiss, dialogMessage: "Delete?" })), EXPECTED.interact);
});

test("every action on a credential, sensitive or CAPTCHA page is a user step, closing the tab is not", () => {
  const tokens = "https://gitlab.example.com/-/user_settings/personal_access_tokens";
  const actions: ActionArgs[] = [
    CLICK,
    { type: { element: "e1", text: "x", replace: false } },
    { hover: { element: "e1" } },
    { wait: { ms: 1, text: null, navigation: null } },
    { navigate: { url: null, link: null, history: "reload" } },
  ];
  for (const action of actions) {
    assert.equal(classify(input({ action, pageUrl: tokens, frameUrl: tokens, target: node("Edit") })).userStep, "credential_page");
  }
  assert.equal(classify(input({ action: { close_tab: {} }, pageUrl: tokens, frameUrl: tokens })).userStep, null);
  const admin = "https://jira.example.com/secure/admin/users";
  const sensitive = {
    pageUrl: admin,
    frameUrl: admin,
    sensitivePages: ["jira.example.com/secure/admin/*"],
  };
  assert.equal(classify(input({ ...sensitive, target: node("Edit") })).userStep, "sensitive_page");
  assert.equal(classify(input({ frameUrl: "https://www.google.com/recaptcha/api2/anchor", target: node("") })).userStep, "captcha");
  const leave: ActionArgs = { navigate: { url: tokens, link: null, history: null } };
  assert.equal(classify(input({ action: leave })).userStep, "credential_page");
  assert.equal(classify(input({ target: node("Tokens", { role: "link" }), destinationUrl: tokens })).userStep, "credential_page");
  assert.equal(classify(input({ action: leave, pageUrl: tokens, frameUrl: tokens, sensitivePages: [] })).userStep, "credential_page");
  const viaLink: ActionArgs = { navigate: { url: null, link: "e3", history: null } };
  assert.equal(classify(input({ action: viaLink, destinationUrl: tokens })).userStep, "credential_page");
  const back: ActionArgs = { navigate: { url: null, link: null, history: "back" } };
  assert.equal(
    classify(input({ action: back, destinationUrl: admin, sensitivePages: sensitive.sensitivePages })).userStep,
    "sensitive_page",
  );
  const away: ActionArgs = {
    navigate: { url: "https://app.example.com/", link: null, history: null },
  };
  assert.equal(classify(input({ action: away, pageUrl: tokens, frameUrl: tokens })).userStep, null);
});

test("a point click is judged like a click, and on a password, code or card field it is the person's step", () => {
  const point: ActionArgs = { click_point: { coordinate: [10, 10], click_count: 1, modifiers: [] } };
  assert.deepEqual(classify(input({ action: point, target: node("Delete") })), EXPECTED.delete);
  assert.deepEqual(classify(input({ action: point, target: node("", { role: "generic", tag: "canvas" }) })), EXPECTED.interact);
  assert.deepEqual(classify(input({ action: point, target: node("Password", { role: "textbox", tag: "input", inputType: "password" }) })), {
    kind: "input",
    userStep: "password",
  });
});

test("typing into the focus is judged as typing, and a line break in it also as Enter", () => {
  const box = node("Reply", { role: "textbox", tag: "textarea" });
  const typed = (text: string, extra: Partial<ClassifyInput> = {}): Classification =>
    classify(input({ action: { type_focus: { text } }, target: box, ...extra }));
  assert.deepEqual(typed("Jan\t1200"), { kind: "input", userStep: null });
  assert.deepEqual(typed("Jan\n"), EXPECTED.submit);
  assert.deepEqual(typed("Jan\n", { form: form([field("x")], { defaultButtonName: "Zapłać" }) }), EXPECTED.pay);
  assert.deepEqual(typed("Jan", { target: node("Password", { role: "textbox", tag: "input", inputType: "password" }) }), {
    kind: "input",
    userStep: "password",
  });
  assert.deepEqual(classify(input({ action: { type_focus: { text: "Jan\n" } }, target: node("", { role: "generic", tag: "canvas" }) })), {
    kind: "input",
    userStep: null,
  });
});

test("a chord is an interaction, Shift+Enter is judged as Enter", () => {
  const box = node("Reply", { role: "textbox", tag: "textarea" });
  assert.deepEqual(classify(input({ action: { press_chord: { key: "Ctrl+B", repeat: 1 } }, target: box })), EXPECTED.interact);
  assert.deepEqual(classify(input({ action: { press_chord: { key: "Shift+Enter", repeat: 1 } }, target: box })), EXPECTED.submit);
});

test("only a password, code or card field step is a field step", () => {
  for (const userStep of ["password", "one_time_code", "payment"] as const) {
    assert.equal(isFieldStep({ kind: "input", userStep }), true, userStep);
  }
  for (const classification of [
    { kind: "submit", userStep: "payment" },
    { kind: "submit", userStep: "grant" },
    { kind: "interact", userStep: "captcha" },
    { kind: "input", userStep: "captcha" },
    { kind: "input", userStep: "sensitive_page" },
    { kind: "input", userStep: null },
  ] as const) {
    assert.equal(isFieldStep(classification), false, JSON.stringify(classification));
  }
});

test("typing into a long settings form with one password field far away is plain input, and the form's submit still names that field", () => {
  const typing: ActionArgs = { type: { element: "e1", text: "Draft: %{title}", replace: true } };
  const template = node("Merge request title template", { role: "textbox", tag: "input", inputType: "text" });
  const settings = form([
    field("Merge request title template"),
    field("Merge request description template", { inputType: null }),
    field("Squash commit message template"),
    field("Merge commit message template"),
    field("Delete source branch", { inputType: "checkbox", textEntry: false, checked: true }),
    field("Webhook secret token", { inputType: "password" }),
  ]);
  assert.deepEqual(explain(input({ action: typing, target: template, form: settings })), {
    classification: { kind: "input", userStep: null },
    stepField: null,
  });
  const save = node("Save changes", { submitsForm: true });
  assert.deepEqual(explain(input({ target: save, form: settings })), {
    classification: { kind: "submit", userStep: "password" },
    stepField: "Webhook secret token",
  });
});

test("a field that only its name calls a password, or a password field that is not shown, makes no sign-in form", () => {
  const typing: ActionArgs = { type: { element: "e1", text: "x", replace: false } };
  const box = node("Comment", { role: "textbox", tag: "input", inputType: "text" });
  for (const other of [field("x", { attributes: "only_allow_merge_if_pipeline_passes pin" }), field("Password", { inputType: "password", visible: false })]) {
    assert.deepEqual(classify(input({ action: typing, target: box, form: form([field("Comment"), other]) })), { kind: "input", userStep: null }, other.name);
  }
});

test("typing into a sign-in form is the person's step and names the password field; so is an account name field of a longer form", () => {
  const typing: ActionArgs = { type: { element: "e1", text: "anna", replace: false } };
  const login = node("Username or email", { role: "textbox", tag: "input", inputType: "text" });
  const signIn = form([field("Username or email"), field("Password", { inputType: "password", autocomplete: "current-password" }), field("Remember me", { inputType: "checkbox", textEntry: false })]);
  assert.deepEqual(explain(input({ action: typing, target: login, form: signIn })), {
    classification: { kind: "input", userStep: "password" },
    stepField: "Password",
  });
  const shown = form([field("Login"), field("Shown password", { wasPassword: true })]);
  assert.equal(explain(input({ action: typing, target: login, form: shown })).stepField, "Shown password");
  const generated = form([field("Login"), field("x", { autocomplete: "new-password" })]);
  assert.equal(classify(input({ action: typing, target: login, form: generated })).userStep, "password");
  const profile = form([field("Name"), field("Surname"), field("Company"), field("Email", { inputType: "email" }), field("Confirm with your password", { inputType: "password" })]);
  const email = node("Email", { role: "textbox", tag: "input", inputType: "email" });
  assert.deepEqual(explain(input({ action: typing, target: email, form: profile })), {
    classification: { kind: "input", userStep: "password" },
    stepField: "Confirm with your password",
  });
  const user = node("Login", { role: "textbox", tag: "input", inputType: "text", autocomplete: "section-a username" });
  assert.equal(classify(input({ action: typing, target: user, form: profile })).userStep, "password");
  const company = node("Company", { role: "textbox", tag: "input", inputType: "text" });
  assert.equal(classify(input({ action: typing, target: company, form: profile })).userStep, null);
});

test("the step field is the target's own label for its own field step, and none for a page step", () => {
  const typing: ActionArgs = { type: { element: "e1", text: "x", replace: false } };
  const code = node("Verification code", { role: "textbox", tag: "input", inputType: "text", autocomplete: "one-time-code" });
  assert.deepEqual(explain(input({ action: typing, target: code })), {
    classification: { kind: "input", userStep: "one_time_code" },
    stepField: "Verification code",
  });
  const sensitive = "https://bank.example.com/transfer";
  assert.deepEqual(explain(input({ action: typing, target: code, pageUrl: sensitive, frameUrl: sensitive, sensitivePages: ["bank.example.com/*"] })), {
    classification: { kind: "input", userStep: "sensitive_page" },
    stepField: null,
  });
  assert.equal(explain(input({ target: node("Save") })).stepField, null);
});
