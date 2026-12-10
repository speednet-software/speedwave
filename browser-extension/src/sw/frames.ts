import { frameMac, verifyFrameMac } from "./crypto.ts";
import { utf8Length } from "./bytes.ts";
import { JsonError, parseStrictJson } from "./json.ts";
import {
  encodeFrame,
  MAX_FRAME_TO_DESKTOP,
  MAX_FRAME_TO_EXTENSION,
  parseBody,
  parseEnvelope,
  ProtocolError,
  type AnyFrame,
  type Bodies,
  type Envelope,
  type FrameType,
} from "./protocol.ts";

export type Direction = "desktop_to_extension" | "extension_to_desktop";

const TYPES_BY_DIRECTION: Record<Direction, ReadonlySet<FrameType>> = {
  desktop_to_extension: new Set<FrameType>([
    "desktop.hello",
    "pair.offer",
    "pair.done",
    "pair.revoke",
    "auth.challenge",
    "auth.ok",
    "session.open",
    "session.close",
    "op.call",
    "error",
    "bye",
  ]),
  extension_to_desktop: new Set<FrameType>([
    "host.hello",
    "ext.hello",
    "pair.request",
    "pair.reveal",
    "pair.revoke",
    "auth.hello",
    "auth.response",
    "session.request",
    "op.result",
    "event",
    "error",
    "bye",
  ]),
};

export function maxFrameBytes(direction: Direction): number {
  return direction === "desktop_to_extension" ? MAX_FRAME_TO_EXTENSION : MAX_FRAME_TO_DESKTOP;
}

export class FrameReader {
  private readonly direction: Direction;
  private readonly seenIds = new Set<string>();
  private key: CryptoKey | null = null;
  private expectedSeq = 0;
  private version: number | null = null;

  constructor(direction: Direction) {
    this.direction = direction;
  }

  authenticate(key: CryptoKey): void {
    this.key = key;
    this.expectedSeq = 0;
    this.seenIds.clear();
  }

  setVersion(version: number): void {
    this.version = version;
  }

  async readText(text: string): Promise<AnyFrame> {
    if (utf8Length(text) > maxFrameBytes(this.direction)) {
      throw new ProtocolError("FRAME_TOO_LARGE", "frame over the limit");
    }
    let value: unknown;
    try {
      value = parseStrictJson(text);
    } catch (error) {
      if (error instanceof JsonError) {
        throw new ProtocolError("BAD_FRAME", `frame: ${error.message}`);
      }
      throw error;
    }
    return this.check(value);
  }

  async readMessage(message: unknown): Promise<AnyFrame> {
    if (utf8Length(JSON.stringify(message) ?? "") > maxFrameBytes(this.direction)) {
      throw new ProtocolError("FRAME_TOO_LARGE", "frame over the limit");
    }
    return this.check(message);
  }

  private async check(value: unknown): Promise<AnyFrame> {
    const envelope = parseEnvelope(value);
    if (!TYPES_BY_DIRECTION[this.direction].has(envelope.type)) {
      throw new ProtocolError("BAD_FRAME", "frame type not allowed in this direction");
    }
    if (this.key === null) {
      if (this.seenIds.has(envelope.id)) {
        throw new ProtocolError("BAD_FRAME", "duplicate id");
      }
      this.seenIds.add(envelope.id);
    }
    await this.checkMac(envelope);
    const body = parseBody(envelope.type, envelope.body);
    const frame = { type: envelope.type, envelope, body } as AnyFrame;
    if (frame.type === "desktop.hello" || frame.type === "ext.hello") {
      if (envelope.v !== frame.body.protocol_max) {
        throw new ProtocolError("BAD_FRAME", "hello v must equal protocol_max");
      }
    } else if (this.version !== null && envelope.v !== this.version) {
      throw new ProtocolError("BAD_FRAME", "v differs from the negotiated version");
    }
    return frame;
  }

  private async checkMac(envelope: Envelope): Promise<void> {
    if (this.key === null) {
      if (envelope.seq !== null || envelope.mac !== null) {
        throw new ProtocolError("BAD_MAC", "seq and mac must be null before auth.ok");
      }
      return;
    }
    if (envelope.seq !== this.expectedSeq) {
      throw new ProtocolError("BAD_MAC", "unexpected seq");
    }
    if (!(await verifyFrameMac(this.key, envelope))) {
      throw new ProtocolError("BAD_MAC", "MAC mismatch");
    }
    this.expectedSeq++;
  }
}

export interface FrameAddress {
  id: string;
  re?: string | null;
  session?: string | null;
  v: number;
}

export class FrameWriter {
  private readonly direction: Direction;
  private key: CryptoKey | null = null;
  private nextSeq = 0;

  constructor(direction: Direction) {
    this.direction = direction;
  }

  authenticate(key: CryptoKey): void {
    this.key = key;
    this.nextSeq = 0;
  }

  async write<T extends FrameType>(type: T, body: Bodies[T], address: FrameAddress): Promise<Envelope> {
    if (!TYPES_BY_DIRECTION[this.direction].has(type)) {
      throw new ProtocolError("INTERNAL", "frame type not sent in this direction");
    }
    const bodyText = JSON.stringify(body);
    parseBody(type, bodyText);
    const envelope: Envelope = {
      v: address.v,
      type,
      id: address.id,
      re: address.re ?? null,
      seq: this.key === null ? null : this.nextSeq,
      session: address.session ?? null,
      body: bodyText,
      mac: null,
    };
    parseEnvelope(envelope);
    if (this.key !== null) {
      envelope.mac = await frameMac(this.key, envelope);
    }
    encodeFrame(envelope, maxFrameBytes(this.direction));
    if (this.key !== null) {
      this.nextSeq++;
    }
    return envelope;
  }
}
