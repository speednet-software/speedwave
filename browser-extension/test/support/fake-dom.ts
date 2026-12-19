export class FakeElement {
  readonly tagName: string;
  className = "";
  title = "";
  type = "";
  disabled = false;
  tabIndex = -1;
  children: (FakeElement | string)[] = [];
  private readonly listeners = new Map<string, ((event: { isTrusted: boolean }) => void)[]>();

  constructor(tag: string) {
    this.tagName = tag.toUpperCase();
  }

  get textContent(): string {
    return this.children.map((child) => (typeof child === "string" ? child : child.textContent)).join("");
  }

  set textContent(text: string) {
    this.children = [text];
  }

  append(...nodes: (FakeElement | string)[]): void {
    this.children.push(...nodes);
  }

  replaceChildren(...nodes: (FakeElement | string)[]): void {
    this.children = [...nodes];
  }

  addEventListener(type: string, listener: (event: { isTrusted: boolean }) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }

  click(): void {
    for (const listener of this.listeners.get("click") ?? []) {
      listener({ isTrusted: true });
    }
  }

  hasClass(name: string): boolean {
    return this.className.split(/\s+/).includes(name);
  }

  all(className: string): FakeElement[] {
    const found: FakeElement[] = [];
    for (const child of this.children) {
      if (typeof child !== "string") {
        if (child.hasClass(className)) {
          found.push(child);
        }
        found.push(...child.all(className));
      }
    }
    return found;
  }

  tags(tag: string): FakeElement[] {
    const found: FakeElement[] = [];
    for (const child of this.children) {
      if (typeof child !== "string") {
        if (child.tagName === tag.toUpperCase()) {
          found.push(child);
        }
        found.push(...child.tags(tag));
      }
    }
    return found;
  }

  one(className: string): FakeElement {
    const [first, ...rest] = this.all(className);
    if (first === undefined || rest.length > 0) {
      throw new Error(`expected one .${className}, found ${rest.length + (first === undefined ? 0 : 1)}`);
    }
    return first;
  }
}

export function installFakeDocument(): void {
  (globalThis as { document?: unknown }).document = {
    createElement: (tag: string) => new FakeElement(tag),
    createTextNode: (text: string) => text,
  };
}
