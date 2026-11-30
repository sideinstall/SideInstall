// Passphrase encryption for the stored state and for export files
// (docs/architecture.md section 9, docs/code-architecture.md section 6).
//
// PBKDF2-SHA256 (600k iterations by default) derives an AES-256-GCM key from
// the passphrase and a random 16-byte salt; every seal uses a fresh 12-byte
// IV. The envelope records all parameters, so they can change later without
// breaking old files.
//
// WebCrypto's `crypto.subtle` exists only in secure contexts (https, or
// http://localhost). On the plain-http dev site it is undefined: `vaultStatus()`
// then reports `available: false` and callers keep plain storage.

export const VAULT_FORMAT = "siw-vault";
export const VAULT_VERSION = 1;
/** OWASP's 2023 figure for PBKDF2-HMAC-SHA256. */
export const PBKDF2_ITERATIONS = 600_000;
const SALT_BYTES = 16;
const IV_BYTES = 12;
/** Binds the ciphertext to this envelope format. */
const AAD = new TextEncoder().encode(`${VAULT_FORMAT}:${VAULT_VERSION}`);

export interface VaultEnvelope {
  format: typeof VAULT_FORMAT;
  version: typeof VAULT_VERSION;
  kdf: { name: "PBKDF2"; hash: "SHA-256"; iterations: number; salt: string };
  cipher: { name: "AES-GCM"; iv: string };
  /** Base64 of AES-GCM(JSON text), tag included. */
  ciphertext: string;
}

export type VaultErrorCode = "unavailable" | "wrong_passphrase" | "bad_envelope" | "empty_passphrase";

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
      st.reason === "insecure_context"
        ? "Encryption needs a secure (https) page"
        : "This browser has no WebCrypto",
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

function randomBytes(n: number): Uint8Array {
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

/** A derived key plus the parameters needed to write a matching envelope. */
export interface VaultKey {
  key: CryptoKey;
  salt: string;
  iterations: number;
}

export async function deriveVaultKey(
  passphrase: string,
  opts: { salt?: string; iterations?: number } = {},
): Promise<VaultKey> {
  const s = requireSubtle();
  if (passphrase.length === 0) throw new VaultError("empty_passphrase", "The passphrase is empty");
  const iterations = opts.iterations ?? PBKDF2_ITERATIONS;
  if (!Number.isInteger(iterations) || iterations < 1) {
    throw new VaultError("bad_envelope", "Invalid PBKDF2 iteration count");
  }
  const salt = opts.salt ?? bytesToBase64(randomBytes(SALT_BYTES));
  const base = await s.importKey("raw", buf(new TextEncoder().encode(passphrase.normalize("NFC"))), "PBKDF2", false, [
    "deriveKey",
  ]);
  const key = await s.deriveKey(
    { name: "PBKDF2", hash: "SHA-256", salt: buf(base64ToBytes(salt)), iterations },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  return { key, salt, iterations };
}

// --- envelopes --------------------------------------------------------------

export function isVaultEnvelope(x: unknown): x is VaultEnvelope {
  const e = x as Partial<VaultEnvelope> | null;
  return (
    !!e &&
    typeof e === "object" &&
    e.format === VAULT_FORMAT &&
    typeof e.ciphertext === "string" &&
    typeof e.kdf?.salt === "string" &&
    typeof e.kdf?.iterations === "number" &&
    typeof e.cipher?.iv === "string"
  );
}

function checkEnvelope(env: VaultEnvelope): void {
  if (!isVaultEnvelope(env)) throw new VaultError("bad_envelope", "Not an encrypted Sideinstall Web file");
  if (env.version !== VAULT_VERSION) {
    throw new VaultError("bad_envelope", `Unsupported vault version ${String(env.version)}`);
  }
  if (env.kdf.name !== "PBKDF2" || env.kdf.hash !== "SHA-256" || env.cipher.name !== "AES-GCM") {
    throw new VaultError("bad_envelope", "Unsupported vault algorithms");
  }
}

/** Encrypts `value` (as JSON) with an already-derived key. */
export async function sealWithKey(value: unknown, vk: VaultKey): Promise<VaultEnvelope> {
  const s = requireSubtle();
  const iv = randomBytes(IV_BYTES);
  const plaintext = new TextEncoder().encode(JSON.stringify(value));
  const ct = await s.encrypt({ name: "AES-GCM", iv: buf(iv), additionalData: buf(AAD) }, vk.key, buf(plaintext));
  return {
    format: VAULT_FORMAT,
    version: VAULT_VERSION,
    kdf: { name: "PBKDF2", hash: "SHA-256", iterations: vk.iterations, salt: vk.salt },
    cipher: { name: "AES-GCM", iv: bytesToBase64(iv) },
    ciphertext: bytesToBase64(new Uint8Array(ct)),
  };
}

/** Encrypts `value` with a passphrase (new random salt). */
export async function seal(
  value: unknown,
  passphrase: string,
  opts: { iterations?: number } = {},
): Promise<VaultEnvelope> {
  return sealWithKey(value, await deriveVaultKey(passphrase, opts));
}

/** Decrypts with a key derived earlier; the key's salt must match the envelope's. */
export async function openWithKey<T = unknown>(env: VaultEnvelope, vk: VaultKey): Promise<T> {
  const s = requireSubtle();
  checkEnvelope(env);
  if (env.kdf.salt !== vk.salt || env.kdf.iterations !== vk.iterations) {
    throw new VaultError("wrong_passphrase", "The envelope was sealed with a different passphrase");
  }
  let plain: ArrayBuffer;
  try {
    plain = await s.decrypt(
      { name: "AES-GCM", iv: buf(base64ToBytes(env.cipher.iv)), additionalData: buf(AAD) },
      vk.key,
      buf(base64ToBytes(env.ciphertext)),
    );
  } catch {
    // AES-GCM authentication failure: wrong key, or the data was altered.
    throw new VaultError("wrong_passphrase", "Wrong passphrase, or the data is damaged");
  }
  try {
    return JSON.parse(new TextDecoder().decode(plain)) as T;
  } catch {
    throw new VaultError("bad_envelope", "The decrypted data is not JSON");
  }
}

/** Decrypts with a passphrase. Also returns the derived key so later saves skip PBKDF2. */
export async function open<T = unknown>(env: VaultEnvelope, passphrase: string): Promise<{ value: T; key: VaultKey }> {
  checkEnvelope(env);
  const key = await deriveVaultKey(passphrase, { salt: env.kdf.salt, iterations: env.kdf.iterations });
  return { value: await openWithKey<T>(env, key), key };
}
