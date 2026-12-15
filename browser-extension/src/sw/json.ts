export type JsonValue = null | boolean | number | string | JsonValue[] | JsonObject;
export interface JsonObject {
  [key: string]: JsonValue;
}

const MAX_DEPTH = 32;
const NUMBER = /-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/y;
const INTEGER = /^-?(?:0|[1-9][0-9]*)$/;
const LONE_SURROGATE = /\p{Cs}/u;

export class JsonError extends Error {}

export function parseStrictJson(text: string): JsonValue {
  const parser = new StrictParser(text);
  return parser.parseDocument();
}

class StrictParser {
  private pos = 0;
  private readonly text: string;

  constructor(text: string) {
    this.text = text;
  }

  parseDocument(): JsonValue {
    this.skipWhitespace();
    const value = this.parseValue(0);
    this.skipWhitespace();
    if (this.pos !== this.text.length) {
      throw new JsonError("trailing characters");
    }
    return value;
  }

  private parseValue(depth: number): JsonValue {
    if (depth > MAX_DEPTH) {
      throw new JsonError("nesting too deep");
    }
    const ch = this.text[this.pos];
    switch (ch) {
      case "{":
        return this.parseObject(depth + 1);
      case "[":
        return this.parseArray(depth + 1);
      case '"':
        return this.parseString();
      case "t":
        return this.parseLiteral("true", true);
      case "f":
        return this.parseLiteral("false", false);
      case "n":
        return this.parseLiteral("null", null);
      default:
        return this.parseNumber();
    }
  }

  private parseObject(depth: number): JsonObject {
    this.pos++;
    const result: JsonObject = Object.create(null) as JsonObject;
    const seen = new Set<string>();
    this.skipWhitespace();
    if (this.text[this.pos] === "}") {
      this.pos++;
      return result;
    }
    for (;;) {
      this.skipWhitespace();
      if (this.text[this.pos] !== '"') {
        throw new JsonError("expected key");
      }
      const key = this.parseString();
      if (seen.has(key)) {
        throw new JsonError("duplicate key");
      }
      seen.add(key);
      this.skipWhitespace();
      this.expect(":");
      this.skipWhitespace();
      result[key] = this.parseValue(depth);
      this.skipWhitespace();
      const next = this.text[this.pos];
      this.pos++;
      if (next === "}") {
        return result;
      }
      if (next !== ",") {
        throw new JsonError("expected , or }");
      }
    }
  }

  private parseArray(depth: number): JsonValue[] {
    this.pos++;
    const result: JsonValue[] = [];
    this.skipWhitespace();
    if (this.text[this.pos] === "]") {
      this.pos++;
      return result;
    }
    for (;;) {
      this.skipWhitespace();
      result.push(this.parseValue(depth));
      this.skipWhitespace();
      const next = this.text[this.pos];
      this.pos++;
      if (next === "]") {
        return result;
      }
      if (next !== ",") {
        throw new JsonError("expected , or ]");
      }
    }
  }

  private parseString(): string {
    this.pos++;
    let out = "";
    for (;;) {
      const code = this.text.charCodeAt(this.pos);
      if (Number.isNaN(code)) {
        throw new JsonError("unterminated string");
      }
      if (code === 0x22) {
        this.pos++;
        if (LONE_SURROGATE.test(out)) {
          throw new JsonError("lone surrogate in string");
        }
        return out;
      }
      if (code < 0x20) {
        throw new JsonError("control character in string");
      }
      if (code === 0x5c) {
        out += this.parseEscape();
        continue;
      }
      out += this.text[this.pos];
      this.pos++;
    }
  }

  private parseEscape(): string {
    const ch = this.text[this.pos + 1];
    this.pos += 2;
    switch (ch) {
      case '"':
        return '"';
      case "\\":
        return "\\";
      case "/":
        return "/";
      case "b":
        return "\b";
      case "f":
        return "\f";
      case "n":
        return "\n";
      case "r":
        return "\r";
      case "t":
        return "\t";
      case "u": {
        const hex = this.text.slice(this.pos, this.pos + 4);
        if (!/^[0-9a-fA-F]{4}$/.test(hex)) {
          throw new JsonError("bad unicode escape");
        }
        this.pos += 4;
        return String.fromCharCode(parseInt(hex, 16));
      }
      default:
        throw new JsonError("bad escape");
    }
  }

  private parseNumber(): number {
    NUMBER.lastIndex = this.pos;
    const match = NUMBER.exec(this.text);
    if (match === null) {
      throw new JsonError("unexpected character");
    }
    this.pos += match[0].length;
    if (!INTEGER.test(match[0]) || match[0] === "-0") {
      throw new JsonError("only integers are allowed");
    }
    const value = Number(match[0]);
    if (!Number.isFinite(value)) {
      throw new JsonError("number out of range");
    }
    return value;
  }

  private parseLiteral<T extends JsonValue>(word: string, value: T): T {
    if (this.text.slice(this.pos, this.pos + word.length) !== word) {
      throw new JsonError("unexpected literal");
    }
    this.pos += word.length;
    return value;
  }

  private expect(ch: string): void {
    if (this.text[this.pos] !== ch) {
      throw new JsonError(`expected ${ch}`);
    }
    this.pos++;
  }

  private skipWhitespace(): void {
    for (;;) {
      const ch = this.text[this.pos];
      if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r") {
        this.pos++;
      } else {
        return;
      }
    }
  }
}
