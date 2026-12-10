import { base64urlDecode, base64urlEncode } from "./bytes.ts";
import {
  authTranscriptHash,
  commitment,
  deriveDirectionKeys,
  derivePairingKey,
  ecdhSharedSecret,
  exportRawPublicKey,
  frameMac,
  hmac,
  importRawPublicKey,
  LABEL_AUTH_DESKTOP,
  LABEL_AUTH_EXTENSION,
  LABEL_PAIR_DONE,
  pairingCode,
  pairTranscriptHash,
  verifyFrameMac,
  verifyHmac,
  type DirectionKeys,
} from "./crypto.ts";
import type { KeyStore } from "./keystore.ts";
import { disconnectCause, type NativePort } from "./native.ts";
import {
  decodeFrameValue,
  encodeFrame,
  LOCAL_RANGE,
  MAX_FRAME_TO_DESKTOP,
  MAX_FRAME_TO_EXTENSION,
  negotiate,
  ProtocolError,
  type AnyFrame,
  type Bodies,
  type ByeReason,
  type Channel,
  type Envelope,
  type ErrorCode,
  type FrameType,
} from "./protocol.ts";
import {
  clearLostSessions,
  getLostSessions,
  getOrCreateInstallId,
  getPairingId,
  setLinkStatus,
  setPairingId,
} from "./state.ts";
import type { LinkState } from "../shared/types.ts";

const FROM_DESKTOP: ReadonlySet<FrameType> = new Set<FrameType>([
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
]);

export const NONCE_LENGTH = 32;

export interface LinkHandlers {
  onSessionOpen(session: string, body: Bodies["session.open"]): Promise<void>;
  onSessionClose(session: string | null, body: Bodies["session.close"]): Promise<void>;
  onOpCall(session: string | null, body: Bodies["op.call"]): Promise<Bodies["op.result"]>;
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
  handlers: LinkHandlers;
}

type Phase =
  | "await_desktop_hello"
  | "unpaired"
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
  private seqIn = 0;
  private seqOut = 0;
  private readonly seenIds = new Set<string>();
  private desktopHello: Envelope | null = null;
  private desktopHelloBody: Bodies["desktop.hello"] | null = null;
  private extHello: Envelope | null = null;
  private authHello: Envelope | null = null;
  private pairingKey: CryptoKey | null = null;
  private pairingId: string | null = null;
  private directionKeys: DirectionKeys | null = null;
  private attempt: PairingAttempt | null = null;
  private inbound: Promise<void> = Promise.resolve();
  private outbound: Promise<void> = Promise.resolve();
  private finalState: LinkState | null = null;
  private finalError: string | null = null;

  constructor(port: NativePort, deps: LinkDeps) {
    this.port = port;
    this.deps = deps;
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

  async start(): Promise<void> {
    await this.status("connecting");
  }

  async startPairing(): Promise<void> {
    if (this.phase !== "unpaired") {
      throw new Error("pairing is possible only when connected and not paired");
    }
    const keyPair = await this.deps.generateKeyPair();
    const extPub = await exportRawPublicKey(keyPair.publicKey);
    const extNonce = this.deps.randomBytes(NONCE_LENGTH);
    this.attempt = { keyPair, extPub, extNonce, tPair: null, pairingKey: null, pairingId: null };
    this.phase = "pair_requested";
    await this.status("pairing");
    await this.send("pair.request", { commitment: base64urlEncode(await commitment(extPub, extNonce)) });
  }

  async requestSession(): Promise<void> {
    this.requireReady();
    await this.send("session.request", {});
  }

  async sendEvent(session: string, body: Bodies["event"]): Promise<void> {
    this.requireReady();
    await this.send("event", body, { session });
  }

  close(): void {
    if (this.phase !== "closed") {
      this.port.disconnect();
      void this.closed();
    }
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
      const frame = decodeFrameValue(message, MAX_FRAME_TO_EXTENSION);
      await this.checkEnvelope(frame);
      await this.dispatch(frame);
    } catch (error) {
      if (error instanceof LinkClosed) {
        return;
      }
      if (error instanceof ProtocolError) {
        await this.fail(error.code);
        return;
      }
      await this.fail("INTERNAL");
    }
  }

  private async checkEnvelope(frame: AnyFrame): Promise<void> {
    const env = frame.envelope;
    if (!FROM_DESKTOP.has(env.type)) {
      throw new ProtocolError("BAD_FRAME", "frame type not sent by Desktop");
    }
    if (this.seenIds.has(env.id)) {
      throw new ProtocolError("BAD_FRAME", "duplicate id");
    }
    this.seenIds.add(env.id);
    const authenticated = this.phase === "ready" || (this.phase === "auth_response_sent" && env.type === "auth.ok");
    if (authenticated) {
      if (env.seq !== this.seqIn || this.directionKeys === null) {
        throw new ProtocolError("BAD_MAC", "unexpected seq");
      }
      if (!(await verifyFrameMac(this.directionKeys.desktopToExtension, env))) {
        throw new ProtocolError("BAD_MAC", "MAC mismatch");
      }
      this.seqIn++;
    } else if (env.seq !== null || env.mac !== null) {
      throw new ProtocolError("BAD_MAC", "seq and mac must be null before auth.ok");
    }
    if (frame.type === "desktop.hello") {
      if (env.v !== frame.body.protocol_max) {
        throw new ProtocolError("BAD_FRAME", "desktop.hello v must equal protocol_max");
      }
    } else if (this.version !== null && env.v !== this.version) {
      throw new ProtocolError("BAD_FRAME", "v differs from the negotiated version");
    }
  }

  private async dispatch(frame: AnyFrame): Promise<void> {
    switch (frame.type) {
      case "error":
        return this.onError(frame.body.code);
      case "bye":
        return this.onBye(frame.body.reason);
      case "pair.revoke":
        return this.onRevoke(frame.body.pairing_id);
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
        if (frame.type === "auth.ok") {
          this.phase = "ready";
          return this.status("ready");
        }
        break;
      case "ready":
        if (frame.type === "session.open") {
          if (frame.envelope.session === null) {
            throw new ProtocolError("BAD_FRAME", "session.open without a session id");
          }
          return this.deps.handlers.onSessionOpen(frame.envelope.session, frame.body);
        }
        if (frame.type === "session.close") {
          return this.deps.handlers.onSessionClose(frame.envelope.session, frame.body);
        }
        if (frame.type === "op.call") {
          const result = await this.deps.handlers.onOpCall(frame.envelope.session, frame.body);
          await this.send("op.result", result, { re: frame.envelope.id, session: frame.envelope.session });
          return;
        }
        break;
      default:
        break;
    }
    throw new ProtocolError("BAD_FRAME", "frame not expected in this phase");
  }

  private async onDesktopHello(envelope: Envelope, body: Bodies["desktop.hello"]): Promise<void> {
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
      capabilities: [],
      ext_install_id: await getOrCreateInstallId(),
      pairing_id: pairingId,
      browser: this.deps.browser,
      limits: { max_frame_to_extension: MAX_FRAME_TO_EXTENSION, max_frame_to_desktop: MAX_FRAME_TO_DESKTOP },
      policy: { managed: false },
      halted: false,
      lost_sessions: lostSessions,
    };
    this.extHello = await this.send("ext.hello", extHello, { v: LOCAL_RANGE.max });
    await clearLostSessions(lostSessions);
    const negotiated = negotiate(LOCAL_RANGE, { min: body.protocol_min, max: body.protocol_max });
    if (!negotiated.ok) {
      this.finalState = negotiated.update === "UPDATE_EXTENSION" ? "update_extension" : "update_desktop";
      await this.send("bye", { reason: "update" }, { v: LOCAL_RANGE.max });
      this.close();
      throw new LinkClosed();
    }
    this.version = negotiated.version;
    if (pairingId !== null && pairingKey !== null) {
      this.pairingId = pairingId;
      this.pairingKey = pairingKey;
      await this.sendAuthHello();
    } else {
      this.phase = "unpaired";
      await this.status("unpaired");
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
    this.phase = "pair_revealed";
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
    this.phase = "auth_hello_sent";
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
    this.phase = "auth_response_sent";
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
      this.phase = "unpaired";
      await this.status("unpaired", null, code);
      return;
    }
    if (this.phase === "ready") {
      await this.deps.handlers.onDesktopError(code);
      await this.status("ready", null, code);
      return;
    }
    this.finalState = "failed";
    this.finalError = code;
    this.close();
  }

  private async onBye(reason: ByeReason): Promise<void> {
    if (reason === "revoked") {
      await this.forgetPairing();
      this.finalState = "unpaired";
    } else if (reason === "update") {
      this.finalState = "update_desktop";
    }
    this.close();
  }

  private async onRevoke(pairingId: string): Promise<void> {
    if (pairingId !== this.pairingId) {
      return;
    }
    await this.forgetPairing();
    this.finalState = "unpaired";
    this.close();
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
    this.close();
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
      this.close();
      return;
    }
    this.close();
  }

  private profileLabel(): string {
    return `${this.deps.browser.brand} ${this.deps.browser.major}`.slice(0, 64);
  }

  private send<T extends FrameType>(
    type: T,
    body: Bodies[T],
    options: { re?: string | null; session?: string | null; v?: number } = {},
  ): Promise<Envelope> {
    const result = this.outbound.then(async () => {
      if (this.phase === "closed") {
        throw new LinkClosed();
      }
      const keys = this.phase === "ready" ? this.directionKeys : null;
      const envelope: Envelope = {
        v: options.v ?? this.version ?? LOCAL_RANGE.max,
        type,
        id: `e${++this.nextId}`,
        re: options.re ?? null,
        seq: keys === null ? null : this.seqOut++,
        session: options.session ?? null,
        body: JSON.stringify(body),
        mac: null,
      };
      if (keys !== null) {
        envelope.mac = await frameMac(keys.extensionToDesktop, envelope);
      }
      encodeFrame(envelope, MAX_FRAME_TO_DESKTOP);
      this.port.postMessage(envelope);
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
      await setLinkStatus({ state, code, error });
    }
  }

  private async closed(): Promise<void> {
    if (this.phase === "closed") {
      return;
    }
    this.phase = "closed";
    this.attempt = null;
    this.directionKeys = null;
    this.pairingKey = null;
    await setLinkStatus({ state: this.finalState ?? "disconnected", code: null, error: this.finalError });
    await this.deps.handlers.onClosed();
  }
}

function base64urlDecodeStrict(text: string): Uint8Array {
  const bytes = base64urlDecode(text);
  if (bytes === null) {
    throw new Error("invalid base64url");
  }
  return bytes;
}
