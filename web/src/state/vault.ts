// Encryption for the stored state and for export files
// (docs/architecture.md section 9, docs/code-architecture.md section 6).
//
// Version 2 (2026-12-01): the data is sealed with a random 256-bit data key
// (AES-256-GCM, a fresh 12-byte IV every time). The data key is stored
// wrapped once for each way to open it, its key slots, as LUKS does:
//   passphrase  PBKDF2-SHA256 (600k iterations, 16-byte salt) → AES-GCM key
//   passkey     the WebAuthn PRF output of a passkey for this site (Face ID,
//               Touch ID; lib/passkey.ts) → HKDF-SHA256 → AES-GCM key
// Each wrap is AES-GCM too. Adding, changing or removing a way to open it
// rewrites only its slot; the data key stays (also as LUKS does), so an old
// copy still opens with whatever opened it then.
//
// Version 1 (PBKDF2 key straight on the data) still opens with its
// passphrase, and is written as version 2 from then on.
//
// WebCrypto's `crypto.subtle` exists only in secure contexts (https, or
// http://localhost). On the plain-http dev site it is undefined: `vaultStatus()`
// then reports `available: false` and callers keep plain storage.

export const VAULT_FORMAT = "siw-vault";
export const VAULT_VERSION = 2;
/** OWASP's 2023 figure for PBKDF2-HMAC-SHA256. */
export const PBKDF2_ITERATIONS = 600_000;
const SALT_BYTES = 16;
const IV_BYTES = 12;
const DATA_KEY_BYTES = 32;
const PRF_SALT_BYTES = 32;
/** Binds each ciphertext to its role in this envelope format. */
const aad = (version: number, role = "data") =>
  new TextEncoder().encode(role === "data" ? `${VAULT_FORMAT}:${version}` : `${VAULT_FORMAT}:${version}:${role}`);

/** AES-GCM of the data key under a slot's key; base64, tag included. */
export interface Wrapped {
  iv: string;
  key: string;
}

export interface PassphraseSlot {
  kind: "passphrase";
  kdf: { name: "PBKDF2"; hash: "SHA-256"; iterations: number; salt: string };
  wrapped: Wrapped;
}

export interface PasskeySlot {
  kind: "passkey";
  /** The site the passkey belongs to (WebAuthn RP ID). */
  rpId: string;
  /** base64url, as WebAuthn has it. */
  credentialId: string;
  /** The PRF input (base64). */
  prfSalt: string;
  wrapped: Wrapped;
}

export type KeySlot = PassphraseSlot | PasskeySlot;

export interface VaultEnvelopeV1 {
  format: typeof VAULT_FORMAT;
  version: 1;
  kdf: { name: "PBKDF2"; hash: "SHA-256"; iterations: number; salt: string };
  cipher: { name: "AES-GCM"; iv: string };
  /** Base64 of AES-GCM(JSON text), tag included. */
  ciphertext: string;
}

export interface VaultEnvelopeV2 {
  format: typeof VAULT_FORMAT;
  version: 2;
  /** The ways to open it. */
  keys: KeySlot[];
  cipher: { name: "AES-GCM"; iv: string };
  /** Base64 of AES-GCM(JSON text) under the data key, tag included. */
  ciphertext: string;
}

export type VaultEnvelope = VaultEnvelopeV1 | VaultEnvelopeV2;

export type VaultErrorCode =
  | "unavailable"
  | "wrong_passphrase"
  | "wrong_passkey"
  | "no_passphrase"
  | "no_passkey"
  | "no_method"
  | "bad_envelope"
  | "empty_passphrase";

export class VaultError extends Error {
  constructor(
    public code: VaultErrorCode,
    message: string,
  ) {
    super(message);
    this.name = "VaultError";
  }
}

export interface VaultStatus {
  available: boolean;
  /** Why not, when unavailable. */
  reason?: "insecure_context" | "no_webcrypto";
}

function subtle(): SubtleCrypto | undefined {
  const c = (globalThis as { crypto?: Crypto }).crypto;
  // On an insecure origin `crypto` exists but `crypto.subtle` is undefined.
  return c && typeof c.subtle === "object" && c.subtle ? c.subtle : undefined;
}

export function vaultStatus(): VaultStatus {
  if (subtle()) return { available: true };
  const secure = (globalThis as { isSecureContext?: boolean }).isSecureContext;
  return { available: false, reason: secure === false ? "insecure_context" : "no_webcrypto" };
}

export function vaultAvailable(): boolean {
  return vaultStatus().available;
}

function requireSubtle(): SubtleCrypto {
  const s = subtle();
  if (!s) {
    const st = vaultStatus();
    throw new VaultError(
      "unavailable",
      st.reason === "insecure_context" ? "Encryption needs a secure (https) page" : "This browser has no WebCrypto",
    );
  }
  return s;
}

// --- base64 -----------------------------------------------------------------

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const CHUNK = 0x8000;
  for (let i = 0; i < bytes.length; i += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(i, i + CHUNK));
  }
  return btoa(binary);
}

export function base64ToBytes(text: string): Uint8Array {
  const binary = atob(text);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

export function randomBytes(n: number): Uint8Array {
  const b = new Uint8Array(n);
  crypto.getRandomValues(b);
  return b;
}

/** Copies into a fresh ArrayBuffer-backed array (WebCrypto's BufferSource typing). */
function buf(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(new ArrayBuffer(bytes.byteLength));
  out.set(bytes);
  return out;
}

// --- keys -------------------------------------------------------------------

/**
 * An open vault: the data key, and the slots that open it. Kept in memory
 * while unlocked, so saves don't ask again.
 */
export interface VaultKey {
  data: Uint8Array;
  keys: KeySlot[];
}

/** A PRF output from a passkey (lib/passkey.ts), for a given salt. */
export interface PasskeySecret {
  credentialId: string;
  rpId: string;
  salt: Uint8Array;
  output: Uint8Array;
}

/** A new vault key, with no way to open it yet. */
export function newVaultKey(): VaultKey {
  return { data: randomBytes(DATA_KEY_BYTES), keys: [] };
}

async function passphraseKek(passphrase: string, salt: string, iterations: number): Promise<CryptoKey> {
  const s = requireSubtle();
  if (passphrase.length === 0) throw new VaultError("empty_passphrase", "The passphrase is empty");
  if (!Number.isInteger(iterations) || iterations < 1) {
    throw new VaultError("bad_envelope", "Invalid PBKDF2 iteration count");
  }
  const base = await s.importKey("raw", buf(new TextEncoder().encode(passphrase.normalize("NFC"))), "PBKDF2", false, [
    "deriveKey",
  ]);
  return s.deriveKey(
    { name: "PBKDF2", hash: "SHA-256", salt: buf(base64ToBytes(salt)), iterations },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
}

async function passkeyKek(output: Uint8Array): Promise<CryptoKey> {
  const s = requireSubtle();
  const base = await s.importKey("raw", buf(output), "HKDF", false, ["deriveKey"]);
  return s.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: buf(new TextEncoder().encode("siw-vault passkey")) },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
}

async function wrap(kek: CryptoKey, data: Uint8Array, kind: KeySlot["kind"]): Promise<Wrapped> {
  const iv = randomBytes(IV_BYTES);
  const ct = await requireSubtle().encrypt({ name: "AES-GCM", iv: buf(iv), additionalData: buf(aad(2, kind)) }, kek, buf(data));
  return { iv: bytesToBase64(iv), key: bytesToBase64(new Uint8Array(ct)) };
}

/** The data key, or null when this key doesn't open the slot. */
async function unwrap(kek: CryptoKey, w: Wrapped, kind: KeySlot["kind"]): Promise<Uint8Array | null> {
  try {
    const plain = await requireSubtle().decrypt(
      { name: "AES-GCM", iv: buf(base64ToBytes(w.iv)), additionalData: buf(aad(2, kind)) },
      kek,
      buf(base64ToBytes(w.key)),
    );
    return new Uint8Array(plain);
  } catch {
    return null;
  }
}

/** `vk` opened (also) by this passphrase; replaces an earlier passphrase. */
export async function withPassphrase(
  vk: VaultKey,
  passphrase: string,
  opts: { iterations?: number } = {},
): Promise<VaultKey> {
  const iterations = opts.iterations ?? PBKDF2_ITERATIONS;
  const salt = bytesToBase64(randomBytes(SALT_BYTES));
  const kek = await passphraseKek(passphrase, salt, iterations);
  const slot: PassphraseSlot = {
    kind: "passphrase",
    kdf: { name: "PBKDF2", hash: "SHA-256", iterations, salt },
    wrapped: await wrap(kek, vk.data, "passphrase"),
  };
  return { data: vk.data, keys: [...vk.keys.filter((k) => k.kind !== "passphrase"), slot] };
}

/** `vk` opened (also) by this passkey; replaces an earlier slot for it. */
export async function withPasskey(vk: VaultKey, secret: PasskeySecret): Promise<VaultKey> {
  const slot: PasskeySlot = {
    kind: "passkey",
    rpId: secret.rpId,
    credentialId: secret.credentialId,
    prfSalt: bytesToBase64(secret.salt),
    wrapped: await wrap(await passkeyKek(secret.output), vk.data, "passkey"),
  };
  const others = vk.keys.filter((k) => !(k.kind === "passkey" && k.credentialId === secret.credentialId));
  return { data: vk.data, keys: [...others, slot] };
}

/** `vk` without the passphrase, or without one passkey. */
export function withoutMethod(vk: VaultKey, which: "passphrase" | { credentialId: string }): VaultKey {
  const keep = (k: KeySlot) =>
    which === "passphrase" ? k.kind !== "passphrase" : !(k.kind === "passkey" && k.credentialId === which.credentialId);
  return { data: vk.data, keys: vk.keys.filter(keep) };
}

/** A fresh PRF input for a new passkey slot. */
export function newPrfSalt(): Uint8Array {
  return randomBytes(PRF_SALT_BYTES);
}

/** What opens it: a passphrase, passkeys (whose PRF salts they need). */
export function vaultMethods(x: VaultEnvelope | VaultKey): { passphrase: boolean; passkeys: PasskeySlot[] } {
  if ("version" in x && x.version === 1) return { passphrase: true, passkeys: [] };
  const keys = (x as VaultEnvelopeV2 | VaultKey).keys;
  return {
    passphrase: keys.some((k) => k.kind === "passphrase"),
    passkeys: keys.filter((k): k is PasskeySlot => k.kind === "passkey"),
  };
}

// --- envelopes --------------------------------------------------------------

type Loose = {
  kind?: unknown;
  version?: unknown;
  format?: unknown;
  ciphertext?: unknown;
  keys?: unknown;
  cipher?: { iv?: unknown };
  wrapped?: { iv?: unknown; key?: unknown };
  kdf?: { salt?: unknown; iterations?: unknown };
  credentialId?: unknown;
  prfSalt?: unknown;
  rpId?: unknown;
} | null;

function isSlot(k: unknown): k is KeySlot {
  const s = k as Loose;
  if (!s || typeof s !== "object" || typeof s.wrapped?.iv !== "string" || typeof s.wrapped?.key !== "string") return false;
  if (s.kind === "passphrase") return typeof s.kdf?.salt === "string" && typeof s.kdf?.iterations === "number";
  if (s.kind === "passkey") return typeof s.credentialId === "string" && typeof s.prfSalt === "string" && typeof s.rpId === "string";
  return false;
}

export function isVaultEnvelope(x: unknown): x is VaultEnvelope {
  const e = x as Loose;
  if (!e || typeof e !== "object" || e.format !== VAULT_FORMAT || typeof e.ciphertext !== "string" || typeof e.cipher?.iv !== "string") {
    return false;
  }
  if (e.version === 1) return typeof e.kdf?.salt === "string" && typeof e.kdf?.iterations === "number";
  if (e.version === 2) return Array.isArray(e.keys) && e.keys.every(isSlot);
  // A newer version: let checkEnvelope say so.
  return typeof e.version === "number";
}

function checkEnvelope(env: VaultEnvelope): void {
  if (!isVaultEnvelope(env)) throw new VaultError("bad_envelope", "Not an encrypted Sideinstall Web file");
  if (env.version !== 1 && env.version !== 2) {
    throw new VaultError("bad_envelope", `Unsupported vault version ${String((env as { version: unknown }).version)}`);
  }
  if (env.cipher.name !== "AES-GCM" || (env.version === 1 && (env.kdf.name !== "PBKDF2" || env.kdf.hash !== "SHA-256"))) {
    throw new VaultError("bad_envelope", "Unsupported vault algorithms");
  }
}

async function decrypt<T>(key: CryptoKey, env: VaultEnvelope, wrong: VaultErrorCode): Promise<T> {
  let plain: ArrayBuffer;
  try {
    plain = await requireSubtle().decrypt(
      { name: "AES-GCM", iv: buf(base64ToBytes(env.cipher.iv)), additionalData: buf(aad(env.version)) },
      key,
      buf(base64ToBytes(env.ciphertext)),
    );
  } catch {
    // AES-GCM authentication failure: wrong key, or the data was altered.
    throw new VaultError(wrong, "Wrong key, or the data is damaged");
  }
  try {
    return JSON.parse(new TextDecoder().decode(plain)) as T;
  } catch {
    throw new VaultError("bad_envelope", "The decrypted data is not JSON");
  }
}

async function dataKey(raw: Uint8Array): Promise<CryptoKey> {
  return requireSubtle().importKey("raw", buf(raw), { name: "AES-GCM" }, false, ["encrypt", "decrypt"]);
}

/** Encrypts `value` (as JSON) with an open vault key (fresh IV). */
export async function sealWithKey(value: unknown, vk: VaultKey): Promise<VaultEnvelopeV2> {
  const s = requireSubtle();
  if (vk.keys.length === 0) throw new VaultError("no_method", "Nothing would open it: add a passphrase or a passkey");
  const iv = randomBytes(IV_BYTES);
  const plaintext = new TextEncoder().encode(JSON.stringify(value));
  const ct = await s.encrypt({ name: "AES-GCM", iv: buf(iv), additionalData: buf(aad(2)) }, await dataKey(vk.data), buf(plaintext));
  return {
    format: VAULT_FORMAT,
    version: 2,
    keys: vk.keys,
    cipher: { name: "AES-GCM", iv: bytesToBase64(iv) },
    ciphertext: bytesToBase64(new Uint8Array(ct)),
  };
}

/** Encrypts `value` with a passphrase only. */
export async function seal(value: unknown, passphrase: string, opts: { iterations?: number } = {}): Promise<VaultEnvelopeV2> {
  return sealWithKey(value, await withPassphrase(newVaultKey(), passphrase, opts));
}

/** Decrypts with an open vault key (one that sealed it, or opened it). */
export async function openWithKey<T = unknown>(env: VaultEnvelope, vk: VaultKey): Promise<T> {
  checkEnvelope(env);
  if (env.version === 1) throw new VaultError("wrong_passphrase", "This older file needs its passphrase");
  return decrypt<T>(await dataKey(vk.data), env, "wrong_passphrase");
}

/**
 * Decrypts with a passphrase. Also returns the open vault key, so later saves
 * skip PBKDF2; a version 1 envelope gets a new data key and passphrase slot.
 */
export async function open<T = unknown>(env: VaultEnvelope, passphrase: string): Promise<{ value: T; key: VaultKey }> {
  checkEnvelope(env);
  if (env.version === 1) {
    const kek = await passphraseKek(passphrase, env.kdf.salt, env.kdf.iterations);
    const value = await decrypt<T>(kek, env, "wrong_passphrase");
    const fresh = newVaultKey();
    const slot: PassphraseSlot = {
      kind: "passphrase",
      kdf: { name: "PBKDF2", hash: "SHA-256", iterations: env.kdf.iterations, salt: env.kdf.salt },
      wrapped: await wrap(kek, fresh.data, "passphrase"),
    };
    return { value, key: { data: fresh.data, keys: [slot] } };
  }
  const slot = env.keys.find((k): k is PassphraseSlot => k.kind === "passphrase");
  if (!slot) throw new VaultError("no_passphrase", "This was locked with a passkey only");
  const kek = await passphraseKek(passphrase, slot.kdf.salt, slot.kdf.iterations);
  const data = await unwrap(kek, slot.wrapped, "passphrase");
  if (!data) throw new VaultError("wrong_passphrase", "Wrong passphrase");
  const key = { data, keys: env.keys };
  return { value: await decrypt<T>(await dataKey(data), env, "wrong_passphrase"), key };
}

/**
 * Decrypts with a passkey: `ask` gets the envelope's passkey slots and
 * returns the PRF output of the one the user picked (lib/passkey.ts).
 */
export async function openWithPasskey<T = unknown>(
  env: VaultEnvelope,
  ask: (slots: PasskeySlot[]) => Promise<{ credentialId: string; output: Uint8Array }>,
): Promise<{ value: T; key: VaultKey }> {
  checkEnvelope(env);
  const slots = vaultMethods(env).passkeys;
  if (slots.length === 0) throw new VaultError("no_passkey", "This wasn't locked with a passkey");
  const got = await ask(slots);
  const slot = slots.find((s) => s.credentialId === got.credentialId);
  if (!slot) throw new VaultError("wrong_passkey", "That passkey doesn't open this");
  const data = await unwrap(await passkeyKek(got.output), slot.wrapped, "passkey");
  if (!data) throw new VaultError("wrong_passkey", "That passkey doesn't open this");
  const key = { data, keys: (env as VaultEnvelopeV2).keys };
  return { value: await decrypt<T>(await dataKey(data), env, "wrong_passkey"), key };
}
