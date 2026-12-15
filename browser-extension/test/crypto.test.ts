import assert from "node:assert/strict";
import { createHash, createHmac, hkdfSync } from "node:crypto";
import { test } from "node:test";
import {
  authTranscriptHash,
  commitment,
  deriveDirectionKeys,
  derivePairingKey,
  ecdhSharedSecret,
  exportRawPublicKey,
  frameMac,
  generateEcdhKeyPair,
  hmac,
  importRawPublicKey,
  pairingCode,
  pairTranscriptHash,
  verifyFrameMac,
  verifyHmac,
} from "../src/sw/crypto.ts";
import type { Envelope } from "../src/sw/protocol.ts";
import { lpBuffer, wireMacInput } from "./support/fake-desktop.ts";
import { importEcdhKeyPair, publicKeyOf, sameHmacKey } from "./support/keys.ts";

const EXT_PRIVATE = Buffer.alloc(32, 0x11);
const DESKTOP_PRIVATE = Buffer.alloc(32, 0x22);
const sha = (...parts: Buffer[]) => parts.reduce((h, p) => h.update(p), createHash("sha256")).digest();
const mac = (key: Buffer, label: string, data: Buffer) => createHmac("sha256", key).update(label).update(data).digest();

test("generated ECDH keys have a non-extractable private half and a 65-byte public key", async () => {
  const pair = await generateEcdhKeyPair();
  assert.equal(pair.privateKey.extractable, false);
  const raw = await exportRawPublicKey(pair.publicKey);
  assert.equal(raw.length, 65);
  assert.equal(raw[0], 4);
});

test("pairing derivation matches an independent node:crypto implementation", async () => {
  const ext = await importEcdhKeyPair(EXT_PRIVATE);
  const extPub = publicKeyOf(EXT_PRIVATE);
  const desktopPub = publicKeyOf(DESKTOP_PRIVATE);
  const extNonce = Buffer.alloc(32, 0x33);
  assert.deepEqual(Buffer.from(await commitment(extPub, extNonce)), sha(extPub, extNonce));

  const transcript = {
    pairingId: Buffer.alloc(16, 0x44).toString("base64url"),
    extInstallId: "3b241101-e2bb-4255-8caf-4136c566a962",
    origin: "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/",
    desktopNonce: Buffer.alloc(32, 0x55).toString("base64url"),
    extPub: extPub.toString("base64url"),
    extNonce: extNonce.toString("base64url"),
    desktopPub: desktopPub.toString("base64url"),
    pairNonce: Buffer.alloc(32, 0x66).toString("base64url"),
  };
  const tPair = Buffer.from(await pairTranscriptHash(transcript));
  const expectedTPair = sha(
    Buffer.from("speedwave-browser-pair-v1"),
    ...[
      transcript.pairingId,
      transcript.extInstallId,
      transcript.origin,
      transcript.desktopNonce,
      transcript.extPub,
      transcript.extNonce,
      transcript.desktopPub,
      transcript.pairNonce,
    ].map((v) => lpBuffer(v)),
  );
  assert.deepEqual(tPair, expectedTPair);

  const z = Buffer.from(await ecdhSharedSecret(ext.privateKey, await importRawPublicKey(desktopPub)));
  const { createECDH } = await import("node:crypto");
  const desktop = createECDH("prime256v1");
  desktop.setPrivateKey(DESKTOP_PRIVATE);
  assert.deepEqual(z, desktop.computeSecret(extPub));

  const key = await derivePairingKey(z, tPair);
  assert.equal(key.extractable, false);
  const expectedK = Buffer.from(hkdfSync("sha256", z, tPair, Buffer.from("speedwave-browser-pairing-key-v1"), 32));
  assert.ok(await sameHmacKey(key, expectedK));

  const digest = sha(Buffer.from("speedwave-browser-pair-code-v1"), tPair);
  assert.equal(await pairingCode(tPair), String(digest.readUInt32BE(0) % 1_000_000).padStart(6, "0"));
  assert.match(await pairingCode(tPair), /^\d{6}$/);

  const done = mac(expectedK, "speedwave-browser-pair-done-v1", tPair);
  assert.ok(await verifyHmac(key, "speedwave-browser-pair-done-v1", tPair, done.toString("base64url")));
  assert.ok(!(await verifyHmac(key, "speedwave-browser-pair-done-v1", tPair, Buffer.alloc(32).toString("base64url"))));
});

test("auth transcript, proofs, direction keys and frame MAC match node:crypto", async () => {
  const rawK = Buffer.alloc(32, 0x77);
  const key = await crypto.subtle.importKey("raw", rawK, { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
  const frame = (type: string, body: string): Envelope => ({ v: 1, type: type as Envelope["type"], id: `${type.replace(".", "_")}1`, re: null, seq: null, session: null, body, mac: null });
  const dh = frame("desktop.hello", '{"a":1}');
  const eh = frame("ext.hello", '{"b":2}');
  const ah = frame("auth.hello", '{"c":3}');
  const tAuth = Buffer.from(await authTranscriptHash(dh, eh, ah));
  const expected = sha(Buffer.from("speedwave-browser-auth-v1"), lpBuffer(wireMacInput(dh)), lpBuffer(wireMacInput(eh)), lpBuffer(wireMacInput(ah)));
  assert.deepEqual(tAuth, expected);

  assert.deepEqual(Buffer.from(await hmac(key, "speedwave-browser-auth-extension-v1", tAuth)), mac(rawK, "speedwave-browser-auth-extension-v1", tAuth));

  const keys = await deriveDirectionKeys(key, tAuth);
  assert.equal(keys.desktopToExtension.extractable, false);
  const d2e = mac(rawK, "speedwave-browser-session-d2e-v1", tAuth);
  const e2d = mac(rawK, "speedwave-browser-session-e2d-v1", tAuth);
  assert.ok(await sameHmacKey(keys.desktopToExtension, d2e));
  assert.ok(await sameHmacKey(keys.extensionToDesktop, e2d));

  const ok: Envelope = { v: 1, type: "auth.ok", id: "d9", re: null, seq: 0, session: null, body: "{}", mac: null };
  ok.mac = createHmac("sha256", d2e).update(wireMacInput(ok)).digest("base64url");
  assert.ok(await verifyFrameMac(keys.desktopToExtension, ok));
  assert.ok(!(await verifyFrameMac(keys.extensionToDesktop, ok)), "a reflected frame must not verify under the other direction key");
  assert.ok(!(await verifyFrameMac(keys.desktopToExtension, { ...ok, seq: 1 })));
  const ours: Envelope = { ...ok, type: "event", id: "e1", body: '{"kind":"stop"}' };
  assert.equal(await frameMac(keys.extensionToDesktop, ours), createHmac("sha256", e2d).update(wireMacInput(ours)).digest("base64url"));
});
