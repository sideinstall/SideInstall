import { afterEach, describe, expect, it, vi } from "vitest";
import {
  base64ToBytes,
  bytesToBase64,
  isVaultEnvelope,
  newPrfSalt,
  newVaultKey,
  open,
  openWithKey,
  openWithPasskey,
  PBKDF2_ITERATIONS,
  seal,
  sealWithKey,
  vaultMethods,
  VaultError,
  vaultStatus,
  withoutMethod,
  withPasskey,
  withPassphrase,
  type PasskeySecret,
  type PasskeySlot,
  type VaultEnvelopeV1,
} from "./vault";

// Fewer iterations keep the suite fast; one test uses the real default.
const FAST = { iterations: 1000 };
const value = { hello: "wörld", n: 42, nested: { list: [1, 2, 3] } };

/** What a passkey's PRF would give: fixed per credential and salt. */
function fakePasskey(credentialId: string): PasskeySecret {
  const salt = newPrfSalt();
  const output = new Uint8Array(32).map((_, i) => (i * 13 + credentialId.length) & 0xff);
  return { credentialId, rpId: "sideinstall.github.io", salt, output };
}

/** A version 1 envelope, as the old code sealed it. */
async function sealV1(v: unknown, passphrase: string, iterations: number): Promise<VaultEnvelopeV1> {
  const salt = crypto.getRandomValues(new Uint8Array(16));
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const base = await crypto.subtle.importKey("raw", new TextEncoder().encode(passphrase), "PBKDF2", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "PBKDF2", hash: "SHA-256", salt, iterations },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt"],
  );
  const ct = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: new TextEncoder().encode("siw-vault:1") },
    key,
    new TextEncoder().encode(JSON.stringify(v)),
  );
  return {
    format: "siw-vault",
    version: 1,
    kdf: { name: "PBKDF2", hash: "SHA-256", iterations, salt: bytesToBase64(salt) },
    cipher: { name: "AES-GCM", iv: bytesToBase64(iv) },
    ciphertext: bytesToBase64(new Uint8Array(ct)),
  };
}

describe("vault", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("round-trips base64", () => {
    const bytes = new Uint8Array(70_000).map((_, i) => (i * 7) & 0xff);
    expect(base64ToBytes(bytesToBase64(bytes))).toEqual(bytes);
  });

  it("encrypts and decrypts with the default 600k iterations", async () => {
    const env = await seal(value, "correct horse battery staple");
    expect(isVaultEnvelope(env)).toBe(true);
    expect(env.version).toBe(2);
    const slot = env.keys[0];
    expect(slot.kind).toBe("passphrase");
    if (slot.kind !== "passphrase") return;
    expect(slot.kdf).toMatchObject({ name: "PBKDF2", hash: "SHA-256", iterations: PBKDF2_ITERATIONS });
    expect(PBKDF2_ITERATIONS).toBeGreaterThanOrEqual(600_000);
    expect(base64ToBytes(slot.kdf.salt)).toHaveLength(16);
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

  it("uses a fresh IV for each seal with an open key", async () => {
    const key = await withPassphrase(newVaultKey(), "pw", FAST);
    const a = await sealWithKey(value, key);
    const b = await sealWithKey(value, key);
    expect(a.cipher.iv).not.toBe(b.cipher.iv);
    expect(a.keys).toEqual(b.keys);
    expect(await openWithKey(a, key)).toEqual(value);
    // The key from open() decrypts later envelopes sealed with it.
    const { key: reopened } = await open(b, "pw");
    expect(await openWithKey(await sealWithKey({ x: 1 }, reopened), key)).toEqual({ x: 1 });
  });

  it("refuses an envelope from a different data key", async () => {
    const k1 = await withPassphrase(newVaultKey(), "pw", FAST);
    const k2 = await withPassphrase(newVaultKey(), "pw", FAST);
    const env = await sealWithKey(value, k1);
    await expect(openWithKey(env, k2)).rejects.toMatchObject({ code: "wrong_passphrase" });
  });

  it("opens with a passkey, the passphrase, or either", async () => {
    const pk = fakePasskey("cred-A");
    const key = await withPasskey(await withPassphrase(newVaultKey(), "pw", FAST), pk);
    const env = await sealWithKey(value, key);
    expect(vaultMethods(env)).toMatchObject({ passphrase: true, passkeys: [{ credentialId: "cred-A", rpId: "sideinstall.github.io" }] });
    expect((await open(env, "pw")).value).toEqual(value);

    const ask = vi.fn(async (_slots: PasskeySlot[]) => ({ credentialId: pk.credentialId, output: pk.output }));
    const opened = await openWithPasskey(env, ask);
    expect(opened.value).toEqual(value);
    // It was asked with this slot's salt.
    expect(ask.mock.calls[0][0][0].prfSalt).toBe(bytesToBase64(pk.salt));
    // A passkey that isn't in it, or the wrong secret, doesn't open it.
    await expect(openWithPasskey(env, async () => ({ credentialId: "other", output: pk.output }))).rejects.toMatchObject({
      code: "wrong_passkey",
    });
    await expect(
      openWithPasskey(env, async () => ({ credentialId: "cred-A", output: new Uint8Array(32) })),
    ).rejects.toMatchObject({ code: "wrong_passkey" });
  });

  it("keeps its data key while ways to open it change", async () => {
    const pk = fakePasskey("cred-B");
    const withBoth = await withPasskey(await withPassphrase(newVaultKey(), "old", FAST), pk);
    const changed = await withPassphrase(withBoth, "new", FAST);
    expect(changed.keys.filter((k) => k.kind === "passphrase")).toHaveLength(1);
    const env = await sealWithKey(value, changed);
    await expect(open(env, "old")).rejects.toMatchObject({ code: "wrong_passphrase" });
    expect((await open(env, "new")).value).toEqual(value);

    const passkeyOnly = withoutMethod(changed, "passphrase");
    const env2 = await sealWithKey(value, passkeyOnly);
    await expect(open(env2, "new")).rejects.toMatchObject({ code: "no_passphrase" });
    expect((await openWithPasskey(env2, async () => pk)).value).toEqual(value);

    const nothing = withoutMethod(passkeyOnly, { credentialId: "cred-B" });
    await expect(sealWithKey(value, nothing)).rejects.toMatchObject({ code: "no_method" });
  });

  it("opens a version 1 envelope and moves it to key slots", async () => {
    const v1 = await sealV1(value, "pw", 1000);
    expect(isVaultEnvelope(v1)).toBe(true);
    expect(vaultMethods(v1)).toEqual({ passphrase: true, passkeys: [] });
    await expect(open(v1, "nope")).rejects.toMatchObject({ code: "wrong_passphrase" });
    const { value: out, key } = await open(v1, "pw");
    expect(out).toEqual(value);
    const v2 = await sealWithKey(out, key);
    expect(v2.version).toBe(2);
    expect((await open(v2, "pw")).value).toEqual(value);
  });

  it("rejects bad envelopes and empty passphrases", async () => {
    await expect(open({ format: "nope" } as never, "pw")).rejects.toMatchObject({ code: "bad_envelope" });
    const env = await seal(value, "pw", FAST);
    await expect(open({ ...env, version: 3 } as never, "pw")).rejects.toMatchObject({ code: "bad_envelope" });
    expect(isVaultEnvelope({ ...env, keys: [{ kind: "magic" }] })).toBe(false);
    await expect(seal(value, "", FAST)).rejects.toMatchObject({ code: "empty_passphrase" });
  });

  it("normalizes the passphrase (NFC)", async () => {
    const env = await seal(value, "café", FAST);
    const { value: out } = await open(env, "café");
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
