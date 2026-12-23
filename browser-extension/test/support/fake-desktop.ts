import { createECDH, createHash, createHmac, hkdfSync, randomBytes, timingSafeEqual } from "node:crypto";
import type { FakePortEnd } from "./fake-chrome.ts";

export interface WireEnvelope {
  v: number;
  type: string;
  id: string;
  re: string | null;
  seq: number | null;
  session: string | null;
  body: string;
  mac: string | null;
}

export function lpBuffer(value: string | Buffer): Buffer {
  const bytes = typeof value === "string" ? Buffer.from(value, "utf8") : value;
  const header = Buffer.alloc(4);
  header.writeUInt32BE(bytes.length);
  return Buffer.concat([header, bytes]);
}

export function wireMacInput(env: WireEnvelope): Buffer {
  return Buffer.concat([
    Buffer.from("speedwave-browser-frame-v1", "utf8"),
    lpBuffer(String(env.v)),
    lpBuffer(env.type),
    lpBuffer(env.id),
    lpBuffer(env.re ?? ""),
    lpBuffer(env.seq === null ? "" : String(env.seq)),
    lpBuffer(env.session ?? ""),
    lpBuffer(env.body),
  ]);
}

function hmacLabel(key: Buffer, label: string, data: Buffer): Buffer {
  return createHmac("sha256", key).update(Buffer.from(label, "utf8")).update(data).digest();
}

function sha256(...parts: Buffer[]): Buffer {
  const hash = createHash("sha256");
  for (const part of parts) {
    hash.update(part);
  }
  return hash.digest();
}

export const HANDSHAKE_STEP_TIMEOUT_MS = 30_000;

export interface StepClock {
  setTimeout(run: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

const realClock: StepClock = {
  setTimeout: (run, ms) => setTimeout(run, ms),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

export class ManualClock implements StepClock {
  private now = 0;
  private nextHandle = 0;
  private readonly timers = new Map<number, { at: number; run: () => void }>();

  setTimeout(run: () => void, ms: number): number {
    const handle = ++this.nextHandle;
    this.timers.set(handle, { at: this.now + ms, run });
    return handle;
  }

  clearTimeout(handle: unknown): void {
    this.timers.delete(handle as number);
  }

  get pending(): number {
    return this.timers.size;
  }

  advance(ms: number): void {
    this.now += ms;
    for (const [handle, timer] of [...this.timers]) {
      if (timer.at <= this.now) {
        this.timers.delete(handle);
        timer.run();
      }
    }
  }
}

export interface SessionPolicy {
  level: "view" | "browse" | "act";
  sites: { mode: "list" | "ask"; rules: string[] };
  consent?: "ask" | "relaxed";
}

export const VIEW_POLICY: SessionPolicy = { level: "view", sites: { mode: "list", rules: [] } };

export interface OpArguments {
  link?: string;
  url?: string;
  direction?: "up" | "down";
  newSite?: boolean;
  region?: [number, number, number, number];
  coordinate?: [number, number];
}

export interface FakeDesktopOptions {
  extensionOrigin: string;
  desktopPrivate?: Buffer;
  desktopNonce?: Buffer;
  pairNonce?: Buffer;
  pairingId?: string;
  instance?: string;
  protocolMin?: number;
  protocolMax?: number;
  pairingWindowOpen?: boolean;
  clock?: StepClock;
  ignore?: string[];
  badProof?: "pair.done" | "auth.challenge";
  holdAuthOk?: boolean;
  activeProject?: string | null;
  capabilities?: string[];
}

interface PairingRecord {
  key: Buffer;
  extInstallId: string;
}

export class FakeDesktop {
  readonly port: FakePortEnd;
  readonly options: FakeDesktopOptions;
  readonly received: WireEnvelope[] = [];
  readonly events: Record<string, unknown>[] = [];
  readonly results = new Map<string, Record<string, unknown>>();
  readonly prepared = new Map<string, Record<string, unknown>>();
  readonly answers: Record<string, unknown>[] = [];
  readonly pairings = new Map<string, PairingRecord>();
  readonly errors: string[] = [];
  readonly closes: { session: string | null; reason: string }[] = [];
  readonly sent: WireEnvelope[] = [];
  code: string | null = null;
  authenticated = false;
  sessionRequests = 0;
  readonly requestedProjects: unknown[] = [];
  private nextId = 0;
  private seqOut = 0;
  private seqIn = 0;
  private keyD2E: Buffer | null = null;
  private keyE2D: Buffer | null = null;
  private desktopHello: WireEnvelope | null = null;
  private extHello: WireEnvelope | null = null;
  private extHelloBody: Record<string, unknown> | null = null;
  private authHello: WireEnvelope | null = null;
  private tAuth: Buffer | null = null;
  private pairingKeyInUse: Buffer | null = null;
  private commitmentValue: string | null = null;
  private pending: { pairingId: string; key: Buffer; tPair: Buffer } | null = null;
  private readonly ecdh = createECDH("prime256v1");
  private readonly clock: StepClock;
  private step: unknown = null;

  constructor(port: FakePortEnd, options: FakeDesktopOptions) {
    this.port = port;
    this.options = options;
    this.clock = options.clock ?? realClock;
    this.ecdh.setPrivateKey(options.desktopPrivate ?? randomBytes(32));
    port.onMessage.addListener((message) => this.receive(message as WireEnvelope));
    port.onDisconnect.addListener(() => this.stopStep());
  }

  end(code: string, bye: string | null = null): void {
    this.stopStep();
    this.send("error", { code });
    if (bye !== null) {
      this.send("bye", { reason: bye });
    }
    this.port.disconnect();
  }

  private awaitStep(): void {
    this.stopStep();
    if (this.port.connected) {
      this.step = this.clock.setTimeout(() => {
        this.step = null;
        this.end("TIMEOUT");
      }, HANDSHAKE_STEP_TIMEOUT_MS);
    }
  }

  private stopStep(): void {
    if (this.step !== null) {
      this.clock.clearTimeout(this.step);
      this.step = null;
    }
  }

  send(type: string, body: unknown, extra: { session?: string | null; re?: string | null; v?: number } = {}): WireEnvelope {
    const env = this.build(type, body, extra);
    this.sent.push(env);
    if (this.port.connected) {
      this.port.postMessage(env);
    }
    return env;
  }

  build(type: string, body: unknown, extra: { session?: string | null; re?: string | null; v?: number } = {}): WireEnvelope {
    const authed = this.keyD2E !== null;
    const env: WireEnvelope = {
      v: extra.v ?? 1,
      type,
      id: `d${++this.nextId}`,
      re: extra.re ?? null,
      seq: authed ? this.seqOut++ : null,
      session: extra.session ?? null,
      body: typeof body === "string" ? body : JSON.stringify(body),
      mac: null,
    };
    if (authed && this.keyD2E !== null) {
      env.mac = createHmac("sha256", this.keyD2E).update(wireMacInput(env)).digest("base64url");
    }
    return env;
  }

  sendRaw(frame: unknown): void {
    this.port.postMessage(frame);
  }

  hello(): void {
    this.desktopHello = this.send(
      "desktop.hello",
      {
        protocol_min: this.options.protocolMin ?? 1,
        protocol_max: this.options.protocolMax ?? 1,
        desktop_version: "0.0.0-test",
        capabilities: this.options.capabilities ?? [],
        desktop_nonce: (this.options.desktopNonce ?? randomBytes(32)).toString("base64url"),
        instance: this.options.instance ?? "0123456789abcdef",
        limits: { max_frame_to_extension: 524288, max_frame_to_desktop: 8388608 },
      },
      { v: this.options.protocolMax ?? 1 },
    );
    this.awaitStep();
  }

  confirm(code: string): boolean {
    const pending = this.pending;
    if (pending === null || code !== this.code || this.extHelloBody === null) {
      return false;
    }
    this.pairings.set(pending.pairingId, {
      key: pending.key,
      extInstallId: String(this.extHelloBody["ext_install_id"]),
    });
    const proof = hmacLabel(pending.key, "speedwave-browser-pair-done-v1", pending.tPair);
    this.send("pair.done", { proof: this.proofToSend("pair.done", proof) });
    this.pending = null;
    this.awaitStep();
    return true;
  }

  reject(): void {
    this.pending = null;
    this.end("AUTH_FAILED");
  }

  openSession(session: string, projectLabel: string, re: string | null = null, policy: SessionPolicy = VIEW_POLICY): void {
    this.send("session.open", { project_label: projectLabel, consent: "ask", ...policy }, { session, re });
  }

  policy(session: string, policy: SessionPolicy): void {
    this.send("session.policy", { consent: "ask", ...policy }, { session });
  }

  call(session: string | null, op: string, tab: string | null, cursor: number | null = null, args: OpArguments = {}): string {
    const body = {
      op,
      tab,
      cursor,
      link: args.link ?? null,
      url: args.url ?? null,
      direction: args.direction ?? null,
      ...(args.newSite === true ? { new_site: true } : {}),
      ...(args.region === undefined ? {} : { region: args.region }),
      ...(args.coordinate === undefined ? {} : { coordinate: args.coordinate }),
    };
    return this.send("op.call", body, { session }).id;
  }

  prepare(session: string, tab: string, action: Record<string, unknown>, prepareId = "p1", ttlMs = 60_000): string {
    return this.send("op.prepare", { prepare_id: prepareId, tab, action, ttl_ms: ttlMs }, { session }).id;
  }

  commit(session: string, prepareId: string, actionDigest: string): string {
    return this.send("op.commit", { prepare_id: prepareId, action_digest: actionDigest }, { session }).id;
  }

  private verifyInbound(env: WireEnvelope): void {
    if (this.keyE2D === null) {
      if (env.seq !== null || env.mac !== null) {
        throw new Error("extension sent seq/mac before auth.ok");
      }
      return;
    }
    if (env.seq !== this.seqIn) {
      throw new Error(`extension seq ${env.seq} expected ${this.seqIn}`);
    }
    const expected = createHmac("sha256", this.keyE2D).update(wireMacInput(env)).digest();
    const actual = Buffer.from(env.mac ?? "", "base64url");
    if (actual.length !== expected.length || !timingSafeEqual(actual, expected)) {
      throw new Error("extension frame MAC mismatch");
    }
    this.seqIn++;
  }

  private receive(env: WireEnvelope): void {
    this.received.push(env);
    this.verifyInbound(env);
    const body = JSON.parse(env.body) as Record<string, unknown>;
    if (this.options.ignore?.includes(env.type) === true) {
      return;
    }
    switch (env.type) {
      case "ext.hello":
        this.extHello = env;
        this.extHelloBody = body;
        this.awaitStep();
        return;
      case "pair.request":
        this.stopStep();
        if (this.options.pairingWindowOpen !== true) {
          this.end("PAIRING_NOT_STARTED");
          return;
        }
        this.commitmentValue = String(body["commitment"]);
        this.send("pair.offer", {
          pairing_id: this.options.pairingId ?? randomBytes(16).toString("base64url"),
          desktop_pub: this.ecdh.getPublicKey().toString("base64url"),
          pair_nonce: (this.options.pairNonce ?? randomBytes(32)).toString("base64url"),
        });
        return;
      case "pair.reveal":
        this.onReveal(body);
        return;
      case "auth.hello":
        this.stopStep();
        this.onAuthHello(env, body);
        return;
      case "auth.response":
        this.onAuthResponse(body);
        return;
      case "session.request":
        this.sessionRequests++;
        this.requestedProjects.push(body["project_label"]);
        return;
      case "event":
        this.events.push(body);
        return;
      case "session.close":
        this.closes.push({ session: env.session, reason: String(body["reason"]) });
        return;
      case "op.result":
        this.results.set(env.re ?? "", body);
        return;
      case "op.prepared":
        this.prepared.set(env.re ?? "", body);
        return;
      case "consent.answer":
        this.answers.push({ session: env.session, ...body });
        return;
      case "error":
        this.errors.push(String(body["code"]));
        return;
      default:
        return;
    }
  }

  private lastOffer(): Record<string, unknown> {
    const offer = [...this.sent].reverse().find((f) => f.type === "pair.offer");
    if (offer === undefined) {
      throw new Error("no offer");
    }
    return JSON.parse(offer.body) as Record<string, unknown>;
  }

  private onReveal(body: Record<string, unknown>): void {
    const extPub = Buffer.from(String(body["ext_pub"]), "base64url");
    const extNonce = Buffer.from(String(body["ext_nonce"]), "base64url");
    if (sha256(extPub, extNonce).toString("base64url") !== this.commitmentValue) {
      this.end("BAD_FRAME");
      return;
    }
    const offer = this.lastOffer();
    const hello = JSON.parse(this.desktopHello?.body ?? "{}") as Record<string, unknown>;
    const z = this.ecdh.computeSecret(extPub);
    const tPair = sha256(
      Buffer.from("speedwave-browser-pair-v1", "utf8"),
      lpBuffer(String(offer["pairing_id"])),
      lpBuffer(String(this.extHelloBody?.["ext_install_id"])),
      lpBuffer(this.options.extensionOrigin),
      lpBuffer(String(hello["desktop_nonce"])),
      lpBuffer(String(body["ext_pub"])),
      lpBuffer(String(body["ext_nonce"])),
      lpBuffer(String(offer["desktop_pub"])),
      lpBuffer(String(offer["pair_nonce"])),
    );
    const key = Buffer.from(hkdfSync("sha256", z, tPair, Buffer.from("speedwave-browser-pairing-key-v1", "utf8"), 32));
    const digest = sha256(Buffer.from("speedwave-browser-pair-code-v1", "utf8"), tPair);
    this.code = String(digest.readUInt32BE(0) % 1_000_000).padStart(6, "0");
    this.pending = { pairingId: String(offer["pairing_id"]), key, tPair };
  }

  private onAuthHello(env: WireEnvelope, body: Record<string, unknown>): void {
    const record = this.pairings.get(String(body["pairing_id"]));
    if (record === undefined || this.desktopHello === null || this.extHello === null) {
      this.end("PAIRING_REVOKED", "revoked");
      return;
    }
    this.authHello = env;
    this.pairingKeyInUse = record.key;
    this.tAuth = sha256(
      Buffer.from("speedwave-browser-auth-v1", "utf8"),
      lpBuffer(wireMacInput(this.desktopHello)),
      lpBuffer(wireMacInput(this.extHello)),
      lpBuffer(wireMacInput(this.authHello)),
    );
    const proof = hmacLabel(record.key, "speedwave-browser-auth-desktop-v1", this.tAuth);
    this.send("auth.challenge", { proof: this.proofToSend("auth.challenge", proof) });
    this.awaitStep();
  }

  private onAuthResponse(body: Record<string, unknown>): void {
    this.stopStep();
    if (this.tAuth === null || this.pairingKeyInUse === null) {
      throw new Error("auth.response out of order");
    }
    const expected = hmacLabel(this.pairingKeyInUse, "speedwave-browser-auth-extension-v1", this.tAuth);
    const actual = Buffer.from(String(body["proof"]), "base64url");
    if (actual.length !== expected.length || !timingSafeEqual(actual, expected)) {
      this.send("bye", { reason: "auth_failed" });
      return;
    }
    this.keyD2E = hmacLabel(this.pairingKeyInUse, "speedwave-browser-session-d2e-v1", this.tAuth);
    const keyE2D = hmacLabel(this.pairingKeyInUse, "speedwave-browser-session-e2d-v1", this.tAuth);
    if (this.options.holdAuthOk === true) {
      return;
    }
    this.keyE2D = keyE2D;
    this.send("auth.ok", {});
    this.authenticated = true;
    this.announce(this.options.activeProject === undefined ? "speedwave" : this.options.activeProject);
  }

  announce(projectLabel: string | null): void {
    this.send("project.active", { project_label: projectLabel });
  }

  private proofToSend(type: "pair.done" | "auth.challenge", proof: Buffer): string {
    if (this.options.badProof === type) {
      proof[0] = (proof[0] ?? 0) ^ 1;
    }
    return proof.toString("base64url");
  }

  forgetPairings(): void {
    this.pairings.clear();
  }
}
