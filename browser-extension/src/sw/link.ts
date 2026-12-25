import { base64urlDecode, base64urlEncode } from "./bytes.ts";
import {
  authTranscriptHash,
  commitment,
  deriveDirectionKeys,
  derivePairingKey,
  ecdhSharedSecret,
  exportRawPublicKey,
  hmac,
  importRawPublicKey,
  LABEL_AUTH_DESKTOP,
  LABEL_AUTH_EXTENSION,
  LABEL_PAIR_DONE,
  pairingCode,
  pairTranscriptHash,
  verifyHmac,
  type DirectionKeys,
} from "./crypto.ts";
import type { KeyStore } from "./keystore.ts";
import { disconnectCause, type NativePort } from "./native.ts";
import { FrameReader, FrameWriter } from "./frames.ts";
import {
  CAPABILITY_ACT_SCREENSHOTS,
  CAPABILITY_LEVEL_ACT,
  CAPABILITY_LEVEL_BROWSE,
  failure,
  LABEL_MAX_LENGTH,
  LOCAL_RANGE,
  MAX_FRAME_TO_DESKTOP,
  MAX_FRAME_TO_EXTENSION,
  PAIRING_WINDOW_SECS,
  negotiate,
  ProtocolError,
  type AnyFrame,
  type Bodies,
  type ByeReason,
  type Channel,
  type Envelope,
  type ErrorCode,
  type FrameType,
  type OpOutput,
  type OpResult,
  type SessionCloseReason,
} from "./protocol.ts";
import {
  clearLostSessions,
  getLostSessions,
  getOrCreateInstallId,
  getPairingId,
  getSession,
  setLinkStatus,
  setPairingId,
} from "./state.ts";
import type { LinkState } from "../shared/types.ts";

export const NONCE_LENGTH = 32;
export const DESKTOP_HELLO_TIMEOUT_MS = 35_000;
const STAGE_TWO_ERRORS: Partial<Record<ErrorCode, ErrorCode>> = {
  SCREENSHOT_OUTDATED: "CAPTURE_FAILED",
  SCREENSHOT_BLOCKED_BY_BROWSER_POLICY: "CAPTURE_FAILED",
};

export interface Clock {
  setTimeout(run: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

export interface LinkHandlers {
  onProjectActive(label: string | null): Promise<void>;
  onSessionOpen(session: string, body: Bodies["session.open"]): Promise<void>;
  onSessionPolicy(session: string, body: Bodies["session.policy"]): Promise<void>;
  onSessionPages(session: string, body: Bodies["session.pages"]): Promise<void>;
  onSessionStop(session: string): Promise<void>;
  onSiteRequest(session: string, body: Bodies["site.request"]): Promise<void>;
  onSessionClose(session: string | null, body: Bodies["session.close"]): Promise<void>;
  onOpCall(session: string | null, body: Bodies["op.call"]): Promise<OpResult>;
  onOpPrepare(session: string, body: Bodies["op.prepare"]): Promise<Bodies["op.prepared"]>;
  onOpCommit(session: string, body: Bodies["op.commit"]): Promise<OpResult>;
  onOpCancel(session: string, body: Bodies["op.cancel"]): void;
  onConsentRequest(session: string, body: Bodies["consent.request"]): Promise<void>;
  onDesktopError(code: ErrorCode): Promise<void>;
  onClosed(): Promise<void>;
}

export interface LinkDeps {
  channel: Channel;
  extVersion: string;
  extensionOrigin: string;
  browser: { brand: string; major: number };
  keyStore: KeyStore;
  randomBytes(length: number): Uint8Array;
  generateKeyPair(): Promise<CryptoKeyPair>;
  clock: Clock;
  now(): number;
  keptError: string | null;
  handlers: LinkHandlers;
}

type Phase =
  | "await_desktop_hello"
  | "pair_requested"
  | "pair_revealed"
  | "auth_hello_sent"
  | "auth_response_sent"
  | "ready"
  | "closed";

interface PairingAttempt {
  keyPair: CryptoKeyPair;
  extPub: Uint8Array;
  extNonce: Uint8Array;
  tPair: Uint8Array | null;
  pairingKey: CryptoKey | null;
  pairingId: string | null;
}

class LinkClosed extends Error {}

export class Link {
  private readonly port: NativePort;
  private readonly deps: LinkDeps;
  private phase: Phase = "await_desktop_hello";
  private version: number | null = null;
  private nextId = 0;
  private readonly reader = new FrameReader("desktop_to_extension");
  private readonly writer = new FrameWriter("extension_to_desktop");
  private desktopHello: Envelope | null = null;
  private desktopHelloBody: Bodies["desktop.hello"] | null = null;
  private extHello: Envelope | null = null;
  private authHello: Envelope | null = null;
  private pairingKey: CryptoKey | null = null;
  private pairingId: string | null = null;
  private directionKeys: DirectionKeys | null = null;
  private attempt: PairingAttempt | null = null;
  private inbound: Promise<void> = Promise.resolve();
  private ops: Promise<void> = Promise.resolve();
  private outbound: Promise<void> = Promise.resolve();
  private finalState: LinkState | null = null;
  private finalError: string | null = null;
  private closing: Promise<void> | null = null;
  private pairingRequested = false;
  private reportedLostSessions: string[] = [];
  private helloTimer: unknown = null;
  private keptError: string | null;
  private wasReady = false;

  constructor(port: NativePort, deps: LinkDeps) {
    this.port = port;
    this.deps = deps;
    this.keptError = deps.keptError;
    port.onMessage.addListener((message) => {
      this.inbound = this.inbound.then(() => this.receive(message));
    });
    port.onDisconnect.addListener(() => {
      const cause = disconnectCause();
      if (this.finalState === null && cause !== "other") {
        this.finalState = cause;
      }
      void this.closed();
    });
  }

  get isClosed(): boolean {
    return this.phase === "closed";
  }

  get isReady(): boolean {
    return this.phase === "ready";
  }

  get reachedReady(): boolean {
    return this.wasReady;
  }

  get announcesScreenshots(): boolean {
    return this.desktopHelloBody?.capabilities.includes(CAPABILITY_ACT_SCREENSHOTS) === true;
  }

  whenClosed(): Promise<void> {
    return this.closing ?? Promise.resolve();
  }

  async start(): Promise<void> {
    this.helloTimer = this.deps.clock.setTimeout(() => this.helloTimedOut(), DESKTOP_HELLO_TIMEOUT_MS);
    await this.status("connecting");
  }

  private helloTimedOut(): void {
    this.helloTimer = null;
    if (this.phase === "await_desktop_hello" && this.desktopHello === null) {
      this.finalState = "disconnected";
      void this.close();
    }
  }

  private stopHelloTimer(): void {
    if (this.helloTimer !== null) {
      this.deps.clock.clearTimeout(this.helloTimer);
      this.helloTimer = null;
    }
  }

  requestPairing(): void {
    if (this.phase !== "await_desktop_hello") {
      throw new Error("pairing is possible only when not paired");
    }
    this.pairingRequested = true;
  }

  async cancelPairing(): Promise<boolean> {
    if (this.phase !== "pair_revealed") {
      return false;
    }
    this.finalState = "unpaired";
    this.keptError = null;
    await this.close();
    return true;
  }

  private async startPairing(): Promise<void> {
    const keyPair = await this.deps.generateKeyPair();
    const extPub = await exportRawPublicKey(keyPair.publicKey);
    const extNonce = this.deps.randomBytes(NONCE_LENGTH);
    this.attempt = { keyPair, extPub, extNonce, tPair: null, pairingKey: null, pairingId: null };
    this.enter("pair_requested");
    await this.status("pairing");
    await this.send("pair.request", { commitment: base64urlEncode(await commitment(extPub, extNonce)) });
  }

  async requestSession(projectLabel: string): Promise<void> {
    this.requireReady();
    await this.send("session.request", { project_label: projectLabel });
  }

  async sendEvent(session: string, body: Bodies["event"]): Promise<void> {
    this.requireReady();
    await this.send("event", body, { session });
  }

  async sendConsentAnswer(session: string, body: Bodies["consent.answer"]): Promise<void> {
    this.requireReady();
    await this.send("consent.answer", body, { session });
  }

  async sendSessionClose(session: string, reason: SessionCloseReason): Promise<void> {
    this.requireReady();
    await this.send("session.close", { reason }, { session });
  }

  close(): Promise<void> {
    if (this.phase !== "closed") {
      this.port.disconnect();
    }
    return this.closed();
  }

  private enter(phase: Exclude<Phase, "closed">): void {
    if (this.phase === "closed") {
      throw new LinkClosed();
    }
    this.phase = phase;
  }

  private requireReady(): void {
    if (this.phase !== "ready") {
      throw new Error("Speedwave Desktop is not connected");
    }
  }

  private async receive(message: unknown): Promise<void> {
    if (this.phase === "closed") {
      return;
    }
    try {
      await this.dispatch(await this.reader.readMessage(message));
    } catch (error) {
      await this.failWith(error);
    }
  }

  private async failWith(error: unknown): Promise<void> {
    if (error instanceof LinkClosed) {
      return;
    }
    if (error instanceof ProtocolError) {
      await this.fail(error.code);
      return;
    }
    await this.fail("INTERNAL");
  }

  private async dispatch(frame: AnyFrame): Promise<void> {
    switch (frame.type) {
      case "error":
        return this.onError(frame.body.code);
      case "bye":
        return this.onBye(frame.body.reason);
      default:
        break;
    }
    switch (this.phase) {
      case "await_desktop_hello":
        if (frame.type === "desktop.hello") {
          return this.onDesktopHello(frame.envelope, frame.body);
        }
        break;
      case "pair_requested":
        if (frame.type === "pair.offer") {
          return this.onPairOffer(frame.body);
        }
        break;
      case "pair_revealed":
        if (frame.type === "pair.done") {
          return this.onPairDone(frame.body);
        }
        break;
      case "auth_hello_sent":
        if (frame.type === "auth.challenge") {
          return this.onAuthChallenge(frame.body);
        }
        break;
      case "auth_response_sent":
        if (frame.type === "auth.ok" && this.directionKeys !== null) {
          this.writer.authenticate(this.directionKeys.extensionToDesktop);
          this.enter("ready");
          this.wasReady = true;
          this.keptError = null;
          await this.status("ready");
          return clearLostSessions(this.reportedLostSessions);
        }
        break;
      case "ready":
        if (frame.type === "project.active") {
          return this.deps.handlers.onProjectActive(frame.body.project_label);
        }
        if (frame.type === "session.open") {
          if (frame.envelope.session === null) {
            throw new ProtocolError("BAD_FRAME", "session.open without a session id");
          }
          this.outsideInbound(this.deps.handlers.onSessionOpen(frame.envelope.session, frame.body));
          return;
        }
        if (frame.type === "session.policy") {
          if (frame.envelope.session === null) {
            throw new ProtocolError("BAD_FRAME", "session.policy without a session id");
          }
          this.outsideInbound(this.deps.handlers.onSessionPolicy(frame.envelope.session, frame.body));
          return;
        }
        if (frame.type === "session.pages" && frame.envelope.session !== null) {
          this.outsideInbound(this.deps.handlers.onSessionPages(frame.envelope.session, frame.body));
          return;
        }
        if (frame.type === "session.stop" && frame.envelope.session !== null) {
          this.outsideInbound(this.deps.handlers.onSessionStop(frame.envelope.session));
          return;
        }
        if (frame.type === "site.request" && frame.envelope.session !== null) {
          this.outsideInbound(this.deps.handlers.onSiteRequest(frame.envelope.session, frame.body));
          return;
        }
        if (frame.type === "session.close") {
          this.outsideInbound(this.deps.handlers.onSessionClose(frame.envelope.session, frame.body));
          return;
        }
        if (frame.type === "op.call") {
          this.queueOpCall(frame.envelope, frame.body);
          return;
        }
        if (frame.type === "op.prepare" && frame.envelope.session !== null) {
          const [session, body] = [frame.envelope.session, frame.body];
          const fallback = { prepare_id: body.prepare_id, report: null, error: "INTERNAL" as const };
          this.queueAct(frame.envelope, "op.prepared", () => this.deps.handlers.onOpPrepare(session, body), fallback);
          return;
        }
        if (frame.type === "op.commit" && frame.envelope.session !== null) {
          const [session, body] = [frame.envelope.session, frame.body];
          this.queueAct(frame.envelope, "op.result", () => this.deps.handlers.onOpCommit(session, body), failure("INTERNAL"));
          return;
        }
        if (frame.type === "op.cancel" && frame.envelope.session !== null) {
          this.deps.handlers.onOpCancel(frame.envelope.session, frame.body);
          return;
        }
        if (frame.type === "consent.request" && frame.envelope.session !== null) {
          this.outsideInbound(this.deps.handlers.onConsentRequest(frame.envelope.session, frame.body));
          return;
        }
        if (frame.type === "pair.revoke") {
          return this.onRevoke(frame.body.pairing_id);
        }
        break;
      default:
        break;
    }
    throw new ProtocolError("BAD_FRAME", "frame not expected in this phase");
  }

  private async onDesktopHello(envelope: Envelope, body: Bodies["desktop.hello"]): Promise<void> {
    this.stopHelloTimer();
    this.desktopHello = envelope;
    this.desktopHelloBody = body;
    let pairingId = await getPairingId();
    let pairingKey: CryptoKey | null = null;
    if (pairingId !== null) {
      pairingKey = await this.deps.keyStore.load();
      if (pairingKey === null) {
        await setPairingId(null);
        pairingId = null;
      }
    }
    const lostSessions = await getLostSessions();
    const extHello: Bodies["ext.hello"] = {
      protocol_min: LOCAL_RANGE.min,
      protocol_max: LOCAL_RANGE.max,
      ext_version: this.deps.extVersion,
      channel: this.deps.channel,
      capabilities: [CAPABILITY_LEVEL_BROWSE, CAPABILITY_LEVEL_ACT, CAPABILITY_ACT_SCREENSHOTS],
      ext_install_id: await getOrCreateInstallId(),
      pairing_id: pairingId,
      browser: this.deps.browser,
      limits: { max_frame_to_extension: MAX_FRAME_TO_EXTENSION, max_frame_to_desktop: MAX_FRAME_TO_DESKTOP },
      policy: { managed: false },
      halted: (await getSession())?.halted === true,
      lost_sessions: lostSessions,
    };
    this.extHello = await this.send("ext.hello", extHello, { v: LOCAL_RANGE.max });
    this.reportedLostSessions = lostSessions;
    const negotiated = negotiate(LOCAL_RANGE, { min: body.protocol_min, max: body.protocol_max });
    if (!negotiated.ok) {
      this.finalState = negotiated.update === "UPDATE_EXTENSION" ? "update_extension" : "update_desktop";
      await this.send("bye", { reason: "update" }, { v: LOCAL_RANGE.max });
      void this.close();
      throw new LinkClosed();
    }
    this.version = negotiated.version;
    this.reader.setVersion(negotiated.version);
    if (pairingId !== null && pairingKey !== null) {
      this.pairingId = pairingId;
      this.pairingKey = pairingKey;
      await this.sendAuthHello();
    } else if (this.pairingRequested) {
      await this.startPairing();
    } else {
      this.finalState = "unpaired";
      void this.close();
      throw new LinkClosed();
    }
  }

  private async onPairOffer(body: Bodies["pair.offer"]): Promise<void> {
    const attempt = this.attempt;
    const hello = this.desktopHelloBody;
    if (attempt === null || hello === null) {
      throw new ProtocolError("BAD_FRAME", "pair.offer without a pairing attempt");
    }
    const extPub = base64urlEncode(attempt.extPub);
    const extNonce = base64urlEncode(attempt.extNonce);
    await this.send("pair.reveal", { ext_pub: extPub, ext_nonce: extNonce, label: this.profileLabel() });
    let desktopPublic: CryptoKey;
    try {
      desktopPublic = await importRawPublicKey(base64urlDecodeStrict(body.desktop_pub));
    } catch {
      throw new ProtocolError("BAD_FRAME", "desktop_pub is not a P-256 point");
    }
    const z = await ecdhSharedSecret(attempt.keyPair.privateKey, desktopPublic);
    const tPair = await pairTranscriptHash({
      pairingId: body.pairing_id,
      extInstallId: await getOrCreateInstallId(),
      origin: this.deps.extensionOrigin,
      desktopNonce: hello.desktop_nonce,
      extPub,
      extNonce,
      desktopPub: body.desktop_pub,
      pairNonce: body.pair_nonce,
    });
    attempt.pairingKey = await derivePairingKey(z, tPair);
    z.fill(0);
    attempt.tPair = tPair;
    attempt.pairingId = body.pairing_id;
    this.enter("pair_revealed");
    await this.status("code", await pairingCode(tPair));
  }

  private async onPairDone(body: Bodies["pair.done"]): Promise<void> {
    const attempt = this.attempt;
    if (attempt === null || attempt.pairingKey === null || attempt.tPair === null || attempt.pairingId === null) {
      throw new ProtocolError("BAD_FRAME", "pair.done without an offer");
    }
    if (!(await verifyHmac(attempt.pairingKey, LABEL_PAIR_DONE, attempt.tPair, body.proof))) {
      await this.abort("auth_failed", "AUTH_FAILED");
    }
    await this.deps.keyStore.save(attempt.pairingKey);
    await setPairingId(attempt.pairingId);
    this.pairingKey = attempt.pairingKey;
    this.pairingId = attempt.pairingId;
    this.attempt = null;
    await this.sendAuthHello();
  }

  private async sendAuthHello(): Promise<void> {
    const pairingId = this.pairingId;
    if (pairingId === null) {
      throw new ProtocolError("INTERNAL", "no pairing id");
    }
    this.enter("auth_hello_sent");
    await this.status("authenticating");
    const extNonce = base64urlEncode(this.deps.randomBytes(NONCE_LENGTH));
    this.authHello = await this.send("auth.hello", { pairing_id: pairingId, ext_nonce: extNonce });
  }

  private async onAuthChallenge(body: Bodies["auth.challenge"]): Promise<void> {
    if (this.desktopHello === null || this.extHello === null || this.authHello === null || this.pairingKey === null) {
      throw new ProtocolError("BAD_FRAME", "auth.challenge out of order");
    }
    const tAuth = await authTranscriptHash(this.desktopHello, this.extHello, this.authHello);
    if (!(await verifyHmac(this.pairingKey, LABEL_AUTH_DESKTOP, tAuth, body.proof))) {
      await this.abort("auth_failed", "AUTH_FAILED");
    }
    const proof = base64urlEncode(await hmac(this.pairingKey, LABEL_AUTH_EXTENSION, tAuth));
    await this.send("auth.response", { proof });
    this.directionKeys = await deriveDirectionKeys(this.pairingKey, tAuth);
    this.reader.authenticate(this.directionKeys.desktopToExtension);
    this.enter("auth_response_sent");
  }

  private async onError(code: ErrorCode): Promise<void> {
    if (code === "PAIRING_REVOKED") {
      await this.forgetPairing();
      this.finalState = "unpaired";
      this.finalError = code;
      return;
    }
    if (code === "BROWSER_NOT_CONNECTED") {
      this.finalState = "desktop_unavailable";
      return;
    }
    if (this.phase === "pair_requested" || this.phase === "pair_revealed") {
      this.attempt = null;
      this.finalState = "unpaired";
      this.finalError = code;
      void this.close();
      return;
    }
    if (this.phase === "ready") {
      await this.deps.handlers.onDesktopError(code);
      await this.status("ready", null, code);
      return;
    }
    if (code === "TIMEOUT") {
      this.finalState = "disconnected";
    } else {
      this.finalState = "failed";
      this.finalError = code;
    }
    void this.close();
  }

  private async onBye(reason: ByeReason): Promise<void> {
    if (reason === "revoked") {
      await this.forgetPairing();
      this.finalState = "unpaired";
    } else if (reason === "update") {
      this.finalState = "update_desktop";
    }
    void this.close();
  }

  private async onRevoke(pairingId: string): Promise<void> {
    if (pairingId !== this.pairingId) {
      return;
    }
    await this.forgetPairing();
    this.finalState = "unpaired";
    void this.close();
  }

  private async forgetPairing(): Promise<void> {
    this.pairingKey = null;
    this.pairingId = null;
    await this.deps.keyStore.remove();
    await setPairingId(null);
  }

  private async abort(reason: ByeReason, code: ErrorCode): Promise<never> {
    this.finalState = "failed";
    this.finalError = code;
    await this.send("bye", { reason });
    void this.close();
    throw new LinkClosed();
  }

  private async fail(code: ErrorCode): Promise<void> {
    if (this.phase === "closed") {
      return;
    }
    this.finalState = "failed";
    this.finalError = code;
    try {
      await this.send("error", { code });
    } catch {
      void this.close();
      return;
    }
    void this.close();
  }

  private profileLabel(): string {
    return `${this.deps.browser.brand} ${this.deps.browser.major}`.slice(0, LABEL_MAX_LENGTH);
  }

  private outsideInbound(work: Promise<void>): void {
    void work.catch((error: unknown) => this.failWith(error));
  }

  private queueOpCall(call: Envelope, body: Bodies["op.call"]): void {
    this.ops = this.ops.then(() => this.answerOpCall(call, body)).catch((error: unknown) => this.failWith(error));
  }

  private queueAct<T extends "op.prepared" | "op.result">(
    call: Envelope,
    type: T,
    answer: () => Promise<Bodies[T]>,
    fallback: Bodies[T],
  ): void {
    this.ops = this.ops
      .then(async () => {
        if (this.phase === "closed") {
          return;
        }
        const address = { re: call.id, session: call.session };
        const body = await answer();
        try {
          await this.send(type, body, address);
        } catch (error) {
          if (!(error instanceof ProtocolError)) {
            throw error;
          }
          await this.send(type, fallback, address);
        }
      })
      .catch((error: unknown) => this.failWith(error));
  }

  private async answerOpCall(call: Envelope, body: Bodies["op.call"]): Promise<void> {
    if (this.phase === "closed") {
      return;
    }
    const address = { re: call.id, session: call.session };
    const result = await this.deps.handlers.onOpCall(call.session, body);
    try {
      await this.send("op.result", result, address);
    } catch (error) {
      if (!(error instanceof ProtocolError)) {
        throw error;
      }
      const tooLargeImage = error.code === "FRAME_TOO_LARGE" && body.op === "screenshot";
      await this.send("op.result", failure(tooLargeImage ? "CAPTURE_FAILED" : "INTERNAL"), address);
    }
  }

  private send<T extends FrameType>(
    type: T,
    body: Bodies[T],
    options: { re?: string | null; session?: string | null; v?: number } = {},
  ): Promise<Envelope | null> {
    const result = this.outbound.then(async () => {
      if (this.phase === "closed") {
        throw new LinkClosed();
      }
      const shaped = this.announcesScreenshots ? body : stageTwoBody(type, body);
      let envelope: Envelope | null = null;
      if (shaped !== null) {
        envelope = await this.writer.write(type, shaped, {
          id: `e${++this.nextId}`,
          re: options.re ?? null,
          session: options.session ?? null,
          v: options.v ?? this.version ?? LOCAL_RANGE.max,
        });
        this.port.postMessage(envelope);
      }
      return envelope;
    });
    this.outbound = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  }

  private async status(state: LinkState, code: string | null = null, error: string | null = null): Promise<void> {
    if (this.phase !== "closed") {
      const expiresAt = code === null ? null : this.deps.now() + PAIRING_WINDOW_SECS * 1000;
      await setLinkStatus({ state, code, expiresAt, error: error ?? this.keptError });
    }
  }

  private closed(): Promise<void> {
    this.closing ??= this.finish();
    return this.closing;
  }

  private async finish(): Promise<void> {
    this.stopHelloTimer();
    this.phase = "closed";
    this.attempt = null;
    this.directionKeys = null;
    this.pairingKey = null;
    await setLinkStatus({ state: this.finalState ?? "disconnected", code: null, expiresAt: null, error: this.finalError ?? this.keptError });
    await this.deps.handlers.onClosed();
  }
}

function stageTwoBody<T extends FrameType>(type: T, body: Bodies[T]): Bodies[T] | null {
  let shaped: unknown = body;
  if (type === "op.result") {
    const { result, error } = body as OpResult;
    shaped = { result: result === null ? null : stageTwoOutput(result), error: stageTwoError(error) };
  } else if (type === "op.prepared") {
    const prepared = body as Bodies["op.prepared"];
    shaped = { ...prepared, report: stageTwoReport(prepared.report), error: stageTwoError(prepared.error) };
  } else if (type === "event" && (body as Bodies["event"]).kind === "screenshots.request") {
    shaped = null;
  }
  return shaped as Bodies[T] | null;
}

function stageTwoOutput(output: OpOutput): OpOutput {
  const shaped = { ...output };
  if ("image" in shaped) {
    delete shaped.frame_origins;
  }
  if ("effect" in shaped) {
    delete shaped.frame_origin;
    delete shaped.control;
  }
  return shaped;
}

function stageTwoReport(report: Bodies["op.prepared"]["report"]): Bodies["op.prepared"]["report"] {
  if (report === null) {
    return null;
  }
  const { step_field: _, ...shaped } = report;
  return shaped;
}

function stageTwoError(error: ErrorCode | null): ErrorCode | null {
  return error === null ? null : (STAGE_TWO_ERRORS[error] ?? error);
}

function base64urlDecodeStrict(text: string): Uint8Array {
  const bytes = base64urlDecode(text);
  if (bytes === null) {
    throw new Error("invalid base64url");
  }
  return bytes;
}
