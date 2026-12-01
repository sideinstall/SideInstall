// Passkeys for this site as an encryption key (state/vault.ts): the WebAuthn
// PRF extension turns a passkey plus a salt into 32 secret bytes, only with
// the user's Face ID / Touch ID. Nothing is sent anywhere: there's no server,
// so the challenge is random and the signature unused.
//
// Passkeys belong to the site that made them (sideinstall.github.io); they
// sync with iCloud Keychain, so an export locked with one opens on the user's
// other Apple devices. Safari has PRF since 18; Chrome since 116.

import { base64ToBytes, bytesToBase64, newPrfSalt, type PasskeySecret, type PasskeySlot } from "../state/vault";

/** "again": a passkey was just made; its key needs a second tap (Safari derives keys only on sign-in). */
export type PasskeyErrorCode = "unsupported" | "cancelled" | "failed" | "again";

export class PasskeyError extends Error {
  constructor(
    public code: PasskeyErrorCode,
    message: string,
  ) {
    super(message);
    this.name = "PasskeyError";
  }
}

type PrfResults = { enabled?: boolean; results?: { first?: BufferSource } };

function random(n: number): Uint8Array<ArrayBuffer> {
  const b = new Uint8Array(new ArrayBuffer(n));
  crypto.getRandomValues(b);
  return b;
}

function ab(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(new ArrayBuffer(bytes.byteLength));
  out.set(bytes);
  return out;
}

export function toBase64url(bytes: ArrayBuffer | Uint8Array): string {
  const b = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let s = "";
  for (const x of b) s += String.fromCharCode(x);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromBase64url(text: string): Uint8Array<ArrayBuffer> {
  const s = atob(text.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((text.length + 3) % 4));
  const out = new Uint8Array(new ArrayBuffer(s.length));
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

function prfOf(cred: PublicKeyCredential): PrfResults | undefined {
  return (cred.getClientExtensionResults() as { prf?: PrfResults }).prf;
}

function bytesOf(x: BufferSource): Uint8Array {
  return x instanceof ArrayBuffer ? new Uint8Array(x) : new Uint8Array(x.buffer, x.byteOffset, x.byteLength);
}

function describe(e: unknown): PasskeyError {
  if (e instanceof PasskeyError) return e;
  const name = (e as { name?: string })?.name;
  // NotAllowedError: cancelled, timed out, or no such passkey here.
  if (name === "NotAllowedError" || name === "AbortError") return new PasskeyError("cancelled", "The passkey request was cancelled");
  return new PasskeyError("failed", String((e as Error)?.message ?? e));
}

/** Whether this browser can make and use passkeys at all (PRF is known only on first use). */
export async function passkeysAvailable(): Promise<boolean> {
  const PKC = (globalThis as { PublicKeyCredential?: typeof PublicKeyCredential }).PublicKeyCredential;
  if (!PKC || !navigator.credentials?.create || !globalThis.isSecureContext) return false;
  const caps = await (PKC as unknown as { getClientCapabilities?: () => Promise<Record<string, boolean>> })
    .getClientCapabilities?.()
    .catch(() => undefined);
  if (caps && "extension:prf" in caps) return !!caps["extension:prf"];
  return (await PKC.isUserVerifyingPlatformAuthenticatorAvailable?.().catch(() => false)) ?? false;
}

/**
 * Asks for one of these passkeys (Face ID) and returns its PRF output for its
 * salt. With no `slots`, any of this site's passkeys, with `salt`.
 */
export async function passkeyOutput(
  slots: Pick<PasskeySlot, "credentialId" | "prfSalt">[],
): Promise<{ credentialId: string; output: Uint8Array }> {
  if (slots.length === 0) throw new PasskeyError("failed", "No passkey to ask for");
  const salts = new Map(slots.map((s) => [s.credentialId, ab(base64ToBytes(s.prfSalt))]));
  // One passkey: plain eval (widest support); several: one salt each.
  const prf =
    slots.length === 1
      ? { eval: { first: salts.get(slots[0].credentialId)! } }
      : { evalByCredential: Object.fromEntries([...salts].map(([id, salt]) => [id, { first: salt }])) };
  let cred: PublicKeyCredential | null;
  try {
    cred = (await navigator.credentials.get({
      publicKey: {
        challenge: random(32),
        allowCredentials: slots.map((s) => ({ type: "public-key", id: fromBase64url(s.credentialId) })),
        userVerification: "required",
        extensions: { prf } as AuthenticationExtensionsClientInputs,
      },
    })) as PublicKeyCredential | null;
  } catch (e) {
    throw describe(e);
  }
  if (!cred) throw new PasskeyError("cancelled", "No passkey was chosen");
  const first = prfOf(cred)?.results?.first;
  if (!first) throw new PasskeyError("unsupported", "This passkey or browser can't derive keys (WebAuthn PRF)");
  return { credentialId: toBase64url(cred.rawId), output: bytesOf(first) };
}

/**
 * Makes a passkey for this site (Face ID) and remembers it. Returns its PRF
 * output for a new salt when the browser gives one at creation; Safari
 * doesn't (it evaluates PRF only on sign-in), so `output` is then missing:
 * get it with passkeyOutput() from the user's next tap, since WebKit wants a
 * fresh gesture for each WebAuthn request.
 */
export async function createPasskey(): Promise<Omit<PasskeySecret, "output"> & { output?: Uint8Array }> {
  const salt = newPrfSalt();
  const rpId = location.hostname;
  let cred: PublicKeyCredential | null;
  try {
    cred = (await navigator.credentials.create({
      publicKey: {
        rp: { name: "Sideinstall Web" },
        user: { id: random(16), name: "Sideinstall Web", displayName: "Sideinstall Web" },
        challenge: random(32),
        pubKeyCredParams: [
          { type: "public-key", alg: -7 },
          { type: "public-key", alg: -257 },
        ],
        authenticatorSelection: { residentKey: "required", userVerification: "required" },
        extensions: { prf: { eval: { first: ab(salt) } } } as AuthenticationExtensionsClientInputs,
      },
    })) as PublicKeyCredential | null;
  } catch (e) {
    throw describe(e);
  }
  if (!cred) throw new PasskeyError("cancelled", "No passkey was made");
  const credentialId = toBase64url(cred.rawId);
  const prf = prfOf(cred);
  if (prf?.enabled === false) {
    throw new PasskeyError("unsupported", "This passkey can't derive keys (WebAuthn PRF); use a passphrase");
  }
  rememberPasskey(credentialId);
  const first = prf?.results?.first;
  return { credentialId, rpId, salt, output: first ? bytesOf(first) : undefined };
}

/** The PRF output for a passkey createPasskey() made without one. */
export async function finishPasskey(made: Omit<PasskeySecret, "output">): Promise<PasskeySecret> {
  const got = await passkeyOutput([{ credentialId: made.credentialId, prfSalt: bytesToBase64(made.salt) }]);
  return { ...made, output: got.output };
}

/** The last passkey made here (its credential ID; not secret), to reuse for exports. */
const REMEMBERED = "siw.passkey";

export function rememberPasskey(credentialId: string): void {
  try {
    localStorage.setItem(REMEMBERED, credentialId);
  } catch {
    // Private mode and the like: exports then make a passkey each time.
  }
}

function remembered(): string | null {
  try {
    return localStorage.getItem(REMEMBERED);
  } catch {
    return null;
  }
}

/**
 * A secret to lock a new file with: one of `known` passkeys (the vault's) or
 * the remembered one, with a new salt; or a new passkey when there's none
 * (throws "again" when its key needs a second tap).
 */
export async function passkeySecretForNewFile(known: string[]): Promise<PasskeySecret> {
  const ids = [...new Set([...known, ...(remembered() ? [remembered()!] : [])])];
  if (ids.length === 0) {
    const made = await createPasskey();
    if (made.output) return { ...made, output: made.output };
    throw new PasskeyError("again", "The passkey was made; tap again to use it");
  }
  const salt = newPrfSalt();
  const prfSalt = bytesToBase64(salt);
  const got = await passkeyOutput(ids.map((credentialId) => ({ credentialId, prfSalt })));
  return { credentialId: got.credentialId, rpId: location.hostname, salt, output: got.output };
}
