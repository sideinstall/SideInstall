import { afterEach, describe, expect, it, vi } from "vitest";
import {
  base64ToBytes,
  bytesToBase64,
  deriveVaultKey,
  isVaultEnvelope,
  open,
  openWithKey,
  PBKDF2_ITERATIONS,
  seal,
  sealWithKey,
  VaultError,
  vaultStatus,
} from "./vault";

// Fewer iterations keep the suite fast; one test uses the real default.
const FAST = { iterations: 1000 };
const value = { hello: "wörld", n: 42, nested: { list: [1, 2, 3] } };

describe("vault", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("round-trips base64", () => {
    const bytes = new Uint8Array(70_000).map((_, i) => (i * 7) & 0xff);
    expect(base64ToBytes(bytesToBase64(bytes))).toEqual(bytes);
  });

  it("encrypts and decrypts with the default 600k iterations", async () => {
    const env = await seal(value, "correct horse battery staple");
    expect(isVaultEnvelope(env)).toBe(true);
    expect(env.kdf).toMatchObject({ name: "PBKDF2", hash: "SHA-256", iterations: PBKDF2_ITERATIONS });
    expect(PBKDF2_ITERATIONS).toBeGreaterThanOrEqual(600_000);
    expect(base64ToBytes(env.kdf.salt)).toHaveLength(16);
    expect(base64ToBytes(env.cipher.iv)).toHaveLength(12);
    expect(env.ciphertext).not.toContain("wörld");
    const { value: out } = await open(env, "correct horse battery staple");
    expect(out).toEqual(value);
  });

  it("rejects a wrong passphrase", async () => {
    const env = await seal(value, "right", FAST);
    await expect(open(env, "wrong")).rejects.toMatchObject({ code: "wrong_passphrase" });
  });

  it("detects tampering", async () => {
    const env = await seal(value, "pw", FAST);
    const ct = base64ToBytes(env.ciphertext);
    ct[0] ^= 1;
    await expect(open({ ...env, ciphertext: bytesToBase64(ct) }, "pw")).rejects.toBeInstanceOf(VaultError);
  });

  it("uses a fresh IV for each seal with a cached key", async () => {
    const key = await deriveVaultKey("pw", FAST);
    const a = await sealWithKey(value, key);
    const b = await sealWithKey(value, key);
    expect(a.cipher.iv).not.toBe(b.cipher.iv);
    expect(a.kdf.salt).toBe(b.kdf.salt);
    expect(await openWithKey(a, key)).toEqual(value);
    // The key from open() decrypts later envelopes sealed with it.
    const { key: reopened } = await open(b, "pw");
    expect(await openWithKey(await sealWithKey({ x: 1 }, reopened), key)).toEqual({ x: 1 });
  });

  it("refuses an envelope from a different key", async () => {
    const k1 = await deriveVaultKey("pw", FAST);
    const k2 = await deriveVaultKey("pw", FAST); // same passphrase, new salt
    const env = await sealWithKey(value, k1);
    await expect(openWithKey(env, k2)).rejects.toMatchObject({ code: "wrong_passphrase" });
  });

  it("rejects bad envelopes and empty passphrases", async () => {
    await expect(open({ format: "nope" } as never, "pw")).rejects.toMatchObject({ code: "bad_envelope" });
    const env = await seal(value, "pw", FAST);
    await expect(open({ ...env, version: 2 } as never, "pw")).rejects.toMatchObject({ code: "bad_envelope" });
    await expect(seal(value, "", FAST)).rejects.toMatchObject({ code: "empty_passphrase" });
  });

  it("normalizes the passphrase (NFC)", async () => {
    const env = await seal(value, "café", FAST);
    const { value: out } = await open(env, "café");
    expect(out).toEqual(value);
  });

  it("reports unavailable without crypto.subtle (insecure origin) instead of crashing", async () => {
    const real = globalThis.crypto;
    vi.stubGlobal("crypto", { getRandomValues: real.getRandomValues.bind(real) });
    vi.stubGlobal("isSecureContext", false);
    expect(vaultStatus()).toEqual({ available: false, reason: "insecure_context" });
    await expect(seal(value, "pw")).rejects.toMatchObject({ code: "unavailable" });
  });
});
