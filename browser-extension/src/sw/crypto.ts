import { base64urlDecode, base64urlEncode, concatBytes, lp, utf8 } from "./bytes.ts";
import { macInput, type Envelope } from "./protocol.ts";

const subtle = globalThis.crypto.subtle;

export const LABEL_PAIR = "speedwave-browser-pair-v1";
export const LABEL_PAIRING_KEY = "speedwave-browser-pairing-key-v1";
export const LABEL_PAIR_CODE = "speedwave-browser-pair-code-v1";
export const LABEL_PAIR_DONE = "speedwave-browser-pair-done-v1";
export const LABEL_AUTH = "speedwave-browser-auth-v1";
export const LABEL_AUTH_DESKTOP = "speedwave-browser-auth-desktop-v1";
export const LABEL_AUTH_EXTENSION = "speedwave-browser-auth-extension-v1";
export const LABEL_SESSION_D2E = "speedwave-browser-session-d2e-v1";
export const LABEL_SESSION_E2D = "speedwave-browser-session-e2d-v1";

const ECDH_P256 = { name: "ECDH", namedCurve: "P-256" } as const;
const HMAC_SHA256 = { name: "HMAC", hash: "SHA-256", length: 256 } as const;

function buf(bytes: Uint8Array): ArrayBuffer {
  return new Uint8Array(bytes).buffer;
}

export function randomBytes(length: number): Uint8Array {
  return globalThis.crypto.getRandomValues(new Uint8Array(length));
}

export async function sha256(...parts: Uint8Array[]): Promise<Uint8Array> {
  return new Uint8Array(await subtle.digest("SHA-256", buf(concatBytes(...parts))));
}

export async function generateEcdhKeyPair(): Promise<CryptoKeyPair> {
  return (await subtle.generateKey(ECDH_P256, false, ["deriveBits"])) as CryptoKeyPair;
}

export async function exportRawPublicKey(key: CryptoKey): Promise<Uint8Array> {
  return new Uint8Array(await subtle.exportKey("raw", key));
}

export async function importRawPublicKey(raw: Uint8Array): Promise<CryptoKey> {
  return subtle.importKey("raw", buf(raw), ECDH_P256, true, []);
}

export async function commitment(extPub: Uint8Array, extNonce: Uint8Array): Promise<Uint8Array> {
  return sha256(extPub, extNonce);
}

export interface PairTranscript {
  pairingId: string;
  extInstallId: string;
  origin: string;
  desktopNonce: string;
  extPub: string;
  extNonce: string;
  desktopPub: string;
  pairNonce: string;
}

export async function pairTranscriptHash(t: PairTranscript): Promise<Uint8Array> {
  return sha256(
    utf8(LABEL_PAIR),
    lp(t.pairingId),
    lp(t.extInstallId),
    lp(t.origin),
    lp(t.desktopNonce),
    lp(t.extPub),
    lp(t.extNonce),
    lp(t.desktopPub),
    lp(t.pairNonce),
  );
}

export async function ecdhSharedSecret(privateKey: CryptoKey, peerPublic: CryptoKey): Promise<Uint8Array> {
  return new Uint8Array(await subtle.deriveBits({ name: "ECDH", public: peerPublic }, privateKey, 256));
}

export async function derivePairingKey(sharedSecret: Uint8Array, tPair: Uint8Array): Promise<CryptoKey> {
  const ikm = await subtle.importKey("raw", buf(sharedSecret), "HKDF", false, ["deriveKey"]);
  return subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: buf(tPair), info: buf(utf8(LABEL_PAIRING_KEY)) },
    ikm,
    HMAC_SHA256,
    false,
    ["sign", "verify"],
  );
}

export async function pairingCode(tPair: Uint8Array): Promise<string> {
  const digest = await sha256(utf8(LABEL_PAIR_CODE), tPair);
  const value = new DataView(digest.buffer, digest.byteOffset, 4).getUint32(0, false);
  return String(value % 1_000_000).padStart(6, "0");
}

export async function hmac(key: CryptoKey, label: string, data: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await subtle.sign("HMAC", key, buf(concatBytes(utf8(label), data))));
}

export async function verifyHmac(key: CryptoKey, label: string, data: Uint8Array, mac: string): Promise<boolean> {
  const signature = base64urlDecode(mac);
  if (signature === null || signature.length !== 32) {
    return false;
  }
  return subtle.verify("HMAC", key, buf(signature), buf(concatBytes(utf8(label), data)));
}

export async function authTranscriptHash(
  desktopHello: Envelope,
  extHello: Envelope,
  authHello: Envelope,
): Promise<Uint8Array> {
  return sha256(utf8(LABEL_AUTH), lp(macInput(desktopHello)), lp(macInput(extHello)), lp(macInput(authHello)));
}

export interface DirectionKeys {
  desktopToExtension: CryptoKey;
  extensionToDesktop: CryptoKey;
}

async function importHmacKey(raw: Uint8Array): Promise<CryptoKey> {
  return subtle.importKey("raw", buf(raw), HMAC_SHA256, false, ["sign", "verify"]);
}

export async function deriveDirectionKeys(pairingKey: CryptoKey, tAuth: Uint8Array): Promise<DirectionKeys> {
  const d2e = await hmac(pairingKey, LABEL_SESSION_D2E, tAuth);
  const e2d = await hmac(pairingKey, LABEL_SESSION_E2D, tAuth);
  const keys = {
    desktopToExtension: await importHmacKey(d2e),
    extensionToDesktop: await importHmacKey(e2d),
  };
  d2e.fill(0);
  e2d.fill(0);
  return keys;
}

export async function frameMac(key: CryptoKey, envelope: Envelope): Promise<string> {
  return base64urlEncode(new Uint8Array(await subtle.sign("HMAC", key, buf(macInput(envelope)))));
}

export async function verifyFrameMac(key: CryptoKey, envelope: Envelope): Promise<boolean> {
  if (envelope.mac === null) {
    return false;
  }
  const signature = base64urlDecode(envelope.mac);
  if (signature === null || signature.length !== 32) {
    return false;
  }
  return subtle.verify("HMAC", key, buf(signature), buf(macInput(envelope)));
}
