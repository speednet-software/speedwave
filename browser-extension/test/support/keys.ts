import { createECDH } from "node:crypto";

export function publicKeyOf(privateScalar: Buffer): Buffer {
  const ecdh = createECDH("prime256v1");
  ecdh.setPrivateKey(privateScalar);
  return ecdh.getPublicKey();
}

export async function importEcdhKeyPair(privateScalar: Buffer): Promise<CryptoKeyPair> {
  const pub = publicKeyOf(privateScalar);
  const jwk = {
    kty: "EC",
    crv: "P-256",
    d: privateScalar.toString("base64url"),
    x: pub.subarray(1, 33).toString("base64url"),
    y: pub.subarray(33, 65).toString("base64url"),
    ext: false,
  };
  const privateKey = await crypto.subtle.importKey("jwk", jwk, { name: "ECDH", namedCurve: "P-256" }, false, ["deriveBits"]);
  const publicKey = await crypto.subtle.importKey("raw", pub, { name: "ECDH", namedCurve: "P-256" }, true, []);
  return { privateKey, publicKey };
}

export async function hmacWithRawKey(rawKey: Buffer, data: Uint8Array): Promise<Buffer> {
  const key = await crypto.subtle.importKey("raw", rawKey, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return Buffer.from(await crypto.subtle.sign("HMAC", key, data));
}

export async function sameHmacKey(key: CryptoKey, rawKey: Buffer): Promise<boolean> {
  const probe = new TextEncoder().encode("speedwave key equality probe");
  const ours = Buffer.from(await crypto.subtle.sign("HMAC", key, probe));
  return ours.equals(await hmacWithRawKey(rawKey, probe));
}
