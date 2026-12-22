export class FakeElement {
  readonly tagName: string;
  className = "";
  title = "";
  type = "";
  disabled = false;
  tabIndex = -1;
  hidden = false;
  id = "";
  parent: FakeElement | null = null;
  children: (FakeElement | string)[] = [];
  readonly attributes = new Map<string, string>();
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
    this.adopt(nodes);
    this.children.push(...nodes);
  }

  prepend(...nodes: (FakeElement | string)[]): void {
    this.adopt(nodes);
    this.children.unshift(...nodes);
  }

  replaceChildren(...nodes: (FakeElement | string)[]): void {
    for (const child of this.children) {
      if (typeof child !== "string") {
        child.parent = null;
      }
    }
    this.children = [];
    this.append(...nodes);
  }

  remove(): void {
    if (this.parent !== null) {
      this.parent.children = this.parent.children.filter((child) => child !== this);
      this.parent = null;
    }
  }

  setAttribute(name: string, value: string): void {
    this.attributes.set(name, value);
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }

  get classList(): { add(name: string): void; remove(name: string): void } {
    return {
      add: (name) => {
        if (!this.hasClass(name)) {
          this.className = `${this.className} ${name}`.trim();
        }
      },
      remove: (name) => {
        this.className = this.className
          .split(/\s+/)
          .filter((c) => c !== "" && c !== name)
          .join(" ");
      },
    };
  }

  get elements(): FakeElement[] {
    return this.children.filter((child): child is FakeElement => typeof child !== "string");
  }

  addEventListener(type: string, listener: (event: { isTrusted: boolean }) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }

  click(): void {
    for (const listener of this.listeners.get("click") ?? []) {
      listener({ isTrusted: true });
    }
  }

  private adopt(nodes: (FakeElement | string)[]): void {
    for (const node of nodes) {
      if (typeof node !== "string") {
        node.remove();
        node.parent = this;
      }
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
    createElementNS: (_namespace: string, tag: string) => new FakeElement(tag),
    createTextNode: (text: string) => text,
  };
}
