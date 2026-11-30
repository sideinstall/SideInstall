// App settings kept in localStorage. Nothing secret goes here.
// Becomes StateV1.settings once the full state format lands
// (docs/code-architecture.md section 6).

/** Apple's own copy of the Apple Music APK; only the two ADI libraries are fetched from it. */
export const APPLE_MUSIC_APK = "https://apps.mzstatic.com/content/android-apple-music-apk/applemusic.apk";

/**
 * SideStore's "New" anisette v3 server, which runs a Mac's ADI. Servers on
 * Apple's Android library no longer get the Xcode token (docs/code-architecture.md
 * section 8). The relay's sideinstall template allows it
 * (templates/sideinstall.toml in sideinstall/WISPProxy); keep the two in step.
 */
export const DEFAULT_ANISETTE_SERVER = "https://new.ani.sidestore.io";

/** Our unicorn fork's build, served from this site (spike S5). */
export const DEFAULT_EMULATOR_WASM = `${import.meta.env.BASE_URL}anisette/emulator.wasm`;

export type AnisetteMode = "remote" | "local";

export interface AnisetteSettings {
  mode: AnisetteMode;
  /** Mode "remote": an anisette v3 server. */
  remote: { serverUrl: string };
  /** Mode "local": compute anisette in the browser with an ARM64 emulator. */
  local: { libraryUrl: string; emulatorUrl: string };
}

export interface SettingsV1 {
  version: 1;
  anisette: AnisetteSettings;
}

const STORAGE_KEY = "siw.settings";

export function defaultSettings(): SettingsV1 {
  return {
    version: 1,
    anisette: {
      mode: "remote",
      remote: { serverUrl: DEFAULT_ANISETTE_SERVER },
      local: { libraryUrl: APPLE_MUSIC_APK, emulatorUrl: DEFAULT_EMULATOR_WASM },
    },
  };
}

export function loadSettings(): SettingsV1 {
  const settings = defaultSettings();
  let stored: unknown;
  try {
    stored = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
  } catch {
    return settings;
  }
  // Take only well-typed fields, so a damaged or older entry can't break the page.
  const a = (stored as { anisette?: Record<string, unknown> } | null)?.anisette;
  if (a?.mode === "remote" || a?.mode === "local") settings.anisette.mode = a.mode;
  const remote = a?.remote as Record<string, unknown> | undefined;
  const local = a?.local as Record<string, unknown> | undefined;
  if (typeof remote?.serverUrl === "string" && !FORMER_DEFAULT_SERVERS.includes(remote.serverUrl)) {
    settings.anisette.remote.serverUrl = remote.serverUrl;
  }
  if (typeof local?.libraryUrl === "string") settings.anisette.local.libraryUrl = local.libraryUrl;
  if (typeof local?.emulatorUrl === "string") settings.anisette.local.emulatorUrl = local.emulatorUrl;
  return settings;
}

/**
 * Earlier defaults. Before only changed values were stored, opening Settings
 * stored the default too, so a stored copy of one of these means "the default".
 */
const FORMER_DEFAULT_SERVERS = ["https://ani.sidestore.io"];

/**
 * Stores only what differs from the defaults, so a new default (anisette
 * servers come and go) reaches everyone who never picked their own.
 */
export function saveSettings(settings: SettingsV1): void {
  const d = defaultSettings().anisette;
  const a = settings.anisette;
  const anisette: Record<string, unknown> = {};
  if (a.mode !== d.mode) anisette.mode = a.mode;
  if (a.remote.serverUrl !== d.remote.serverUrl) anisette.remote = { serverUrl: a.remote.serverUrl };
  const local: Record<string, string> = {};
  if (a.local.libraryUrl !== d.local.libraryUrl) local.libraryUrl = a.local.libraryUrl;
  if (a.local.emulatorUrl !== d.local.emulatorUrl) local.emulatorUrl = a.local.emulatorUrl;
  if (Object.keys(local).length > 0) anisette.local = local;
  localStorage.setItem(STORAGE_KEY, JSON.stringify({ version: 1, anisette }));
}

// --- URL checks -----------------------------------------------------------

/** A problem stops the setting from being used; a note is only advice. */
export type UrlProblem = "empty" | "invalid" | "insecure" | "query" | "fragment" | "not_wasm";
export type UrlNote = "cross_origin";

export interface UrlCheck {
  problem?: UrlProblem;
  note?: UrlNote;
}

function isLocalHost(hostname: string): boolean {
  return (
    hostname === "localhost" ||
    hostname.endsWith(".localhost") ||
    hostname === "127.0.0.1" ||
    hostname === "[::1]"
  );
}

/** https everywhere; plain http only for a server on this machine. */
function isSecure(url: URL): boolean {
  return url.protocol === "https:" || (url.protocol === "http:" && isLocalHost(url.hostname));
}

function parseAbsolute(value: string): URL | UrlProblem {
  const text = value.trim();
  if (text === "") return "empty";
  try {
    return new URL(text);
  } catch {
    return "invalid";
  }
}

/** An anisette v3 server: its base URL, without a query or fragment. */
export function checkServerUrl(value: string): UrlCheck {
  const url = parseAbsolute(value);
  if (typeof url === "string") return { problem: url };
  if (!isSecure(url)) return { problem: "insecure" };
  if (url.search || url.hash) return { problem: "query" };
  return {};
}

/**
 * Where the two Apple libraries come from: an APK or zip that holds
 * lib/arm64-v8a/libCoreADI.so and lib/arm64-v8a/libstoreservicescore.so,
 * or a folder URL (ending in "/") that holds the two files.
 */
export function checkLibraryUrl(value: string): UrlCheck {
  const url = parseAbsolute(value);
  if (typeof url === "string") return { problem: url };
  if (!isSecure(url)) return { problem: "insecure" };
  if (url.hash) return { problem: "fragment" };
  // Apple's CDN has no CORS headers, so that one goes over Wisp; anything else is fetched directly.
  if (url.hostname !== "apps.mzstatic.com") return { note: "cross_origin" };
  return {};
}

export function libraryUrlKind(value: string): "folder" | "archive" {
  try {
    return new URL(value.trim()).pathname.endsWith("/") ? "folder" : "archive";
  } catch {
    return "archive";
  }
}

/**
 * The emulator: a bare .wasm module, never a JS file. It gets only the imports
 * we hand it, so it has no way to reach the network or the page.
 */
export function checkEmulatorUrl(value: string, base: string = location.href): UrlCheck {
  const text = value.trim();
  if (text === "") return { problem: "empty" };
  let url: URL;
  try {
    url = new URL(text, base);
  } catch {
    return { problem: "invalid" };
  }
  if (!isSecure(url)) return { problem: "insecure" };
  if (url.hash) return { problem: "fragment" };
  if (!url.pathname.endsWith(".wasm")) return { problem: "not_wasm" };
  if (url.origin !== new URL(base).origin) return { note: "cross_origin" };
  return {};
}

/** Whether the chosen anisette source has no blocking problem. */
export function anisetteUsable(a: AnisetteSettings): boolean {
  if (a.mode === "remote") return !checkServerUrl(a.remote.serverUrl).problem;
  return !checkLibraryUrl(a.local.libraryUrl).problem && !checkEmulatorUrl(a.local.emulatorUrl).problem;
}
