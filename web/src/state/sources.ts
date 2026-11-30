// AltStore / SideStore source JSON (docs/architecture.md section 11):
// parsing, fetching, version comparison and update detection.
//
// Formats handled:
// - AltStore "v2" sources: apps[].versions[] (version, buildVersion, date,
//   downloadURL, size, sha256, minOSVersion, maxOSVersion, localizedDescription).
// - Legacy AltStore sources: apps[].version / versionDate / versionDescription /
//   downloadURL / size at the app level.
// - SideStore: apps[].releaseChannels = [{ track, releases: [...] }] (an object
//   keyed by track is accepted too).
// Malformed apps or versions are skipped with a warning instead of failing the
// whole source.

import type { AppRecord, SourceRecord } from "./types";

export interface SourceVersion {
  version: string;
  buildVersion?: string;
  /** As given by the source (usually ISO 8601). */
  date?: string;
  downloadURL: string;
  size?: number;
  sha256?: string;
  minOSVersion?: string;
  maxOSVersion?: string;
  localizedDescription?: string;
}

export interface SourceApp {
  bundleIdentifier: string;
  name: string;
  developerName?: string;
  subtitle?: string;
  iconURL?: string;
  localizedDescription?: string;
  tintColor?: string;
  category?: string;
  screenshotURLs: string[];
  /** The default track, newest first. */
  versions: SourceVersion[];
  /** SideStore release tracks ("stable", "beta", "nightly", …), newest first. */
  channels: Record<string, SourceVersion[]>;
  beta?: boolean;
}

export interface Source {
  name: string;
  identifier?: string;
  sourceURL?: string;
  iconURL?: string;
  website?: string;
  subtitle?: string;
  description?: string;
  tintColor?: string;
  apps: SourceApp[];
  /** What was skipped while parsing. */
  warnings: string[];
}

export type SourceErrorCode = "not_source" | "not_json" | "http" | "network" | "too_large" | "bad_url";

export class SourceError extends Error {
  constructor(
    public code: SourceErrorCode,
    message: string,
    public status?: number,
  ) {
    super(message);
    this.name = "SourceError";
  }
}

// --- parsing ------------------------------------------------------------------

type Obj = Record<string, unknown>;

function isObj(x: unknown): x is Obj {
  return typeof x === "object" && x !== null && !Array.isArray(x);
}
function optStr(x: unknown): string | undefined {
  if (typeof x === "string") {
    const t = x.trim();
    return t === "" ? undefined : t;
  }
  return undefined;
}
/** Versions are sometimes written as numbers in hand-made sources. */
function versionStr(x: unknown): string | undefined {
  if (typeof x === "number" && Number.isFinite(x)) return String(x);
  return optStr(x);
}
function optNum(x: unknown): number | undefined {
  const n = typeof x === "number" ? x : typeof x === "string" && x.trim() !== "" ? Number(x) : NaN;
  return Number.isFinite(n) && n >= 0 ? n : undefined;
}
function urlStr(x: unknown, base?: string): string | undefined {
  const s = optStr(x);
  if (!s) return undefined;
  try {
    const u = base ? new URL(s, base) : new URL(s);
    return u.protocol === "https:" || u.protocol === "http:" ? u.href : undefined;
  } catch {
    return undefined;
  }
}

/** `legacy`: x is an app object carrying its latest version's fields. */
function parseVersion(x: unknown, base: string | undefined, legacy = false): SourceVersion | null {
  if (!isObj(x)) return null;
  const version = versionStr(x.version);
  const downloadURL = urlStr(x.downloadURL, base);
  if (!version || !downloadURL) return null;
  const v: SourceVersion = { version, downloadURL };
  const buildVersion = versionStr(x.buildVersion);
  if (buildVersion) v.buildVersion = buildVersion;
  const date = optStr(x.date) ?? optStr(x.versionDate);
  if (date) v.date = date;
  const size = optNum(x.size);
  if (size !== undefined) v.size = size;
  const sha256 = optStr(x.sha256);
  if (sha256) v.sha256 = sha256.toLowerCase();
  const minOS = versionStr(x.minOSVersion);
  if (minOS) v.minOSVersion = minOS;
  const maxOS = versionStr(x.maxOSVersion);
  if (maxOS) v.maxOSVersion = maxOS;
  // On an app object, localizedDescription describes the app, not the version.
  const desc = legacy ? optStr(x.versionDescription) : (optStr(x.localizedDescription) ?? optStr(x.versionDescription));
  if (desc) v.localizedDescription = desc;
  return v;
}

function parseVersionList(x: unknown, base: string | undefined, warn: (m: string) => void, what: string): SourceVersion[] {
  if (!Array.isArray(x)) return [];
  const out: SourceVersion[] = [];
  x.forEach((item, i) => {
    const v = parseVersion(item, base);
    if (v) out.push(v);
    else warn(`${what}: skipped version #${i + 1} (no version or download URL)`);
  });
  return out;
}

function parseChannels(x: unknown, base: string | undefined, warn: (m: string) => void, what: string) {
  const channels: Record<string, SourceVersion[]> = {};
  const add = (track: unknown, releases: unknown) => {
    const name = optStr(track)?.toLowerCase();
    if (!name) return;
    const list = parseVersionList(releases, base, warn, `${what} (${name})`);
    if (list.length > 0) channels[name] = [...(channels[name] ?? []), ...list];
  };
  if (Array.isArray(x)) {
    for (const ch of x) if (isObj(ch)) add(ch.track ?? ch.name ?? ch.channel, ch.releases ?? ch.versions);
  } else if (isObj(x)) {
    for (const [track, releases] of Object.entries(x)) {
      add(track, isObj(releases) ? (releases.releases ?? releases.versions) : releases);
    }
  }
  for (const k of Object.keys(channels)) channels[k] = sortVersions(channels[k]);
  return channels;
}

function parseScreenshots(app: Obj, base: string | undefined): string[] {
  const out: string[] = [];
  const push = (v: unknown) => {
    const u = urlStr(isObj(v) ? v.imageURL : v, base);
    if (u) out.push(u);
  };
  if (Array.isArray(app.screenshotURLs)) app.screenshotURLs.forEach(push);
  const s = app.screenshots;
  if (Array.isArray(s)) s.forEach(push);
  else if (isObj(s)) for (const list of Object.values(s)) if (Array.isArray(list)) list.forEach(push);
  return [...new Set(out)];
}

function parseApp(x: unknown, base: string | undefined, warn: (m: string) => void, index: number): SourceApp | null {
  if (!isObj(x)) {
    warn(`Skipped app #${index + 1} (not an object)`);
    return null;
  }
  const bundleIdentifier = optStr(x.bundleIdentifier);
  const name = optStr(x.name) ?? bundleIdentifier;
  if (!bundleIdentifier || !name) {
    warn(`Skipped app #${index + 1} (no bundle identifier)`);
    return null;
  }
  const what = `${name} (${bundleIdentifier})`;
  let versions = parseVersionList(x.versions, base, warn, what);
  if (versions.length === 0) {
    // Legacy: the latest version at the app level.
    const legacy = parseVersion(x, base, true);
    if (legacy) versions = [legacy];
  }
  const channels = parseChannels(x.releaseChannels, base, warn, what);
  if (versions.length === 0) {
    // A SideStore entry may carry only channels; the "stable" one is the default.
    versions = channels.stable ?? channels[Object.keys(channels)[0]] ?? [];
  }
  if (versions.length === 0) warn(`${what}: no downloadable version`);
  const app: SourceApp = {
    bundleIdentifier,
    name,
    screenshotURLs: parseScreenshots(x, base),
    versions: sortVersions(versions),
    channels,
  };
  const developerName = optStr(x.developerName);
  if (developerName) app.developerName = developerName;
  const subtitle = optStr(x.subtitle);
  if (subtitle) app.subtitle = subtitle;
  const iconURL = urlStr(x.iconURL, base);
  if (iconURL) app.iconURL = iconURL;
  const desc = optStr(x.localizedDescription);
  if (desc) app.localizedDescription = desc;
  const tint = optStr(x.tintColor);
  if (tint) app.tintColor = tint;
  const category = optStr(x.category);
  if (category) app.category = category;
  if (x.beta === true) app.beta = true;
  return app;
}

/**
 * Parses a source document. Throws SourceError("not_source") when it is not
 * a source at all; individual bad apps only add warnings.
 * `url` (where it came from) resolves relative URLs.
 */
export function parseSource(json: unknown, url?: string): Source {
  if (!isObj(json) || !Array.isArray(json.apps)) {
    throw new SourceError("not_source", "Not an AltStore/SideStore source (no apps list)");
  }
  const warnings: string[] = [];
  const warn = (m: string) => warnings.push(m);
  const base = url ? urlStr(url) : undefined;
  const apps: SourceApp[] = [];
  const seen = new Set<string>();
  json.apps.forEach((a, i) => {
    const app = parseApp(a, base, warn, i);
    if (!app) return;
    if (seen.has(app.bundleIdentifier)) {
      warn(`Duplicate app ${app.bundleIdentifier}; kept the first`);
      return;
    }
    seen.add(app.bundleIdentifier);
    apps.push(app);
  });
  const source: Source = {
    name: optStr(json.name) ?? (base ? new URL(base).hostname : "Source"),
    apps,
    warnings,
  };
  const identifier = optStr(json.identifier);
  if (identifier) source.identifier = identifier;
  const sourceURL = urlStr(json.sourceURL, base);
  if (sourceURL) source.sourceURL = sourceURL;
  const iconURL = urlStr(json.iconURL, base);
  if (iconURL) source.iconURL = iconURL;
  const website = urlStr(json.website, base);
  if (website) source.website = website;
  const subtitle = optStr(json.subtitle);
  if (subtitle) source.subtitle = subtitle;
  const description = optStr(json.description);
  if (description) source.description = description;
  const tint = optStr(json.tintColor);
  if (tint) source.tintColor = tint;
  return source;
}

// --- versions -----------------------------------------------------------------

const PRERELEASE_RANK: Record<string, number> = {
  dev: 0,
  snapshot: 0,
  nightly: 0,
  alpha: 1,
  a: 1,
  beta: 2,
  b: 2,
  pre: 3,
  preview: 3,
  rc: 4,
  c: 4,
};

type Token = number | string;

function suffixTokens(s: string): Token[] {
  return (s.toLowerCase().match(/\d+|[a-z]+/g) ?? []).map((t) => (/^\d+$/.test(t) ? Number(t) : t));
}

function compareTokens(a: Token, b: Token): number {
  if (typeof a === "number" && typeof b === "number") return a - b;
  // SemVer: numeric identifiers sort before alphanumeric ones.
  if (typeof a === "number") return -1;
  if (typeof b === "number") return 1;
  const ra = PRERELEASE_RANK[a];
  const rb = PRERELEASE_RANK[b];
  if (ra !== undefined && rb !== undefined) return ra - rb;
  if (ra !== undefined) return -1;
  if (rb !== undefined) return 1;
  return a < b ? -1 : a > b ? 1 : 0;
}

function splitVersion(v: string): { core: number[]; suffix: string } {
  // Drop a leading "v", build metadata ("+abc") and a trailing build in parentheses.
  const s = v
    .trim()
    .replace(/^v(?=\d)/i, "")
    .replace(/\+.*$/, "")
    .replace(/\s*\(.*\)\s*$/, "");
  const m = /^(\d+(?:\.\d+)*)(.*)$/.exec(s);
  if (!m) return { core: [], suffix: s };
  return { core: m[1].split(".").map(Number), suffix: m[2].replace(/^[-._\s]+/, "") };
}

/**
 * Compares dotted numeric versions: "1.10" > "1.9", "1.0" == "1.0.0",
 * "v2" == "2". A suffix marks a pre-release ("1.0b2" < "1.0-rc1" < "1.0"),
 * compared token by token (dev/nightly < alpha < beta < pre < rc).
 * Returns <0, 0 or >0.
 */
export function compareVersions(a: string, b: string): number {
  const va = splitVersion(a);
  const vb = splitVersion(b);
  const n = Math.max(va.core.length, vb.core.length);
  for (let i = 0; i < n; i++) {
    const d = (va.core[i] ?? 0) - (vb.core[i] ?? 0);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  if (va.suffix === vb.suffix) return 0;
  if (va.suffix === "") return 1;
  if (vb.suffix === "") return -1;
  const ta = suffixTokens(va.suffix);
  const tb = suffixTokens(vb.suffix);
  for (let i = 0; i < Math.min(ta.length, tb.length); i++) {
    const d = compareTokens(ta[i], tb[i]);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  return ta.length === tb.length ? 0 : ta.length < tb.length ? -1 : 1;
}

/** Compares versions, then build versions when both have one. */
function compareSourceVersions(a: SourceVersion, b: SourceVersion): number {
  const d = compareVersions(a.version, b.version);
  if (d !== 0 || !a.buildVersion || !b.buildVersion) return d;
  return compareVersions(a.buildVersion, b.buildVersion);
}

/** Newest first; stable for equal versions (source order kept). */
export function sortVersions(list: SourceVersion[]): SourceVersion[] {
  return list
    .map((v, i) => ({ v, i }))
    .sort((x, y) => compareSourceVersions(y.v, x.v) || x.i - y.i)
    .map((x) => x.v);
}

function osAllows(v: SourceVersion, osVersion: string | undefined): boolean {
  if (!osVersion) return true;
  if (v.minOSVersion && compareVersions(osVersion, v.minOSVersion) < 0) return false;
  if (v.maxOSVersion && compareVersions(osVersion, v.maxOSVersion) > 0) return false;
  return true;
}

/** The versions of a track; unknown or empty tracks fall back to the default list. */
export function versionsFor(app: SourceApp, channel?: string): SourceVersion[] {
  const ch = channel?.toLowerCase();
  if (ch && app.channels[ch]?.length) return app.channels[ch];
  return app.versions;
}

/** The newest version on a track that runs on `osVersion` (when given). */
export function latestVersion(app: SourceApp, opts: { channel?: string; osVersion?: string } = {}): SourceVersion | undefined {
  return versionsFor(app, opts.channel).find((v) => osAllows(v, opts.osVersion));
}

// --- fetching -----------------------------------------------------------------

/** Fetches through another path (the engine, over the relay) when CORS blocks `fetch`. */
export type FallbackFetch = (url: string) => Promise<Response | string | Uint8Array | ArrayBuffer>;

export interface FetchedSource {
  url: string;
  source: Source;
  /** The JSON as fetched, for SourceRecord.cache. */
  raw: unknown;
  /** RFC 3339. */
  fetchedAt: string;
  via: "direct" | "fallback";
}

/** Sources run to a few MB with news and screenshots. */
export const MAX_SOURCE_BYTES = 20 * 1024 * 1024;

export function checkSourceUrl(url: string): URL {
  let u: URL;
  try {
    u = new URL(url.trim());
  } catch {
    throw new SourceError("bad_url", "Not a valid URL");
  }
  const local = u.hostname === "localhost" || u.hostname === "127.0.0.1" || u.hostname === "[::1]";
  if (!(u.protocol === "https:" || (u.protocol === "http:" && local))) {
    throw new SourceError("bad_url", "Sources must use https");
  }
  return u;
}

async function bodyText(body: Response | string | Uint8Array | ArrayBuffer): Promise<string> {
  if (typeof body === "string") {
    if (body.length > MAX_SOURCE_BYTES) throw new SourceError("too_large", "The source is too large");
    return body;
  }
  if (body instanceof Response) {
    if (!body.ok) throw new SourceError("http", `HTTP ${body.status}`, body.status);
    const len = Number(body.headers.get("content-length"));
    if (Number.isFinite(len) && len > MAX_SOURCE_BYTES) throw new SourceError("too_large", "The source is too large");
    const buf = await body.arrayBuffer();
    if (buf.byteLength > MAX_SOURCE_BYTES) throw new SourceError("too_large", "The source is too large");
    return new TextDecoder().decode(buf);
  }
  if (body.byteLength > MAX_SOURCE_BYTES) throw new SourceError("too_large", "The source is too large");
  return new TextDecoder().decode(body);
}

/**
 * Fetches and parses a source. Tries `fetch` first; a network-level failure
 * (which is how a CORS refusal shows up) goes to `fallbackFetch` if given.
 * An HTTP error from the server is final.
 */
export async function fetchSource(
  url: string,
  fallbackFetch?: FallbackFetch,
  opts: { signal?: AbortSignal; fetchImpl?: typeof fetch } = {},
): Promise<FetchedSource> {
  const u = checkSourceUrl(url).href;
  const doFetch = opts.fetchImpl ?? globalThis.fetch.bind(globalThis);
  let text: string;
  let via: FetchedSource["via"] = "direct";
  let res: Response | undefined;
  try {
    res = await doFetch(u, {
      cache: "no-cache",
      credentials: "omit",
      redirect: "follow",
      headers: { accept: "application/json" },
      signal: opts.signal,
    });
  } catch (e) {
    if (opts.signal?.aborted) throw e;
    if (!fallbackFetch) throw new SourceError("network", `Could not fetch the source: ${String((e as Error)?.message ?? e)}`);
  }
  if (res) {
    text = await bodyText(res);
  } else {
    via = "fallback";
    try {
      text = await bodyText(await fallbackFetch!(u));
    } catch (e) {
      if (e instanceof SourceError) throw e;
      throw new SourceError("network", `Could not fetch the source: ${String((e as Error)?.message ?? e)}`);
    }
  }
  let raw: unknown;
  try {
    raw = JSON.parse(text.replace(/^﻿/, ""));
  } catch {
    throw new SourceError("not_json", "The source is not JSON");
  }
  return { url: u, source: parseSource(raw, u), raw, fetchedAt: new Date().toISOString(), via };
}

/** Builds a SourceRecord to store from a fetch result. */
export function toSourceRecord(f: FetchedSource): SourceRecord {
  return { url: f.url, name: f.source.name, fetchedAt: f.fetchedAt, cache: f.raw };
}

// --- updates ------------------------------------------------------------------

export interface ParsedSourceEntry {
  url: string;
  source: Source;
}

export type SourceInput = ParsedSourceEntry | SourceRecord;

/** Parses stored records' caches; records without a usable cache are skipped. */
export function parsedSources(inputs: readonly SourceInput[]): ParsedSourceEntry[] {
  const out: ParsedSourceEntry[] = [];
  for (const s of inputs) {
    if ("source" in s && s.source) {
      out.push({ url: s.url, source: s.source });
      continue;
    }
    const cache = (s as SourceRecord).cache;
    if (cache === undefined) continue;
    try {
      out.push({ url: s.url, source: parseSource(cache, s.url) });
    } catch {
      // A damaged cache counts as no cache.
    }
  }
  return out;
}

export interface UpdateInfo {
  app: AppRecord;
  sourceUrl: string;
  sourceApp: SourceApp;
  /** The installed version. */
  current: string;
  latest: SourceVersion;
  channel?: string;
}

function sameUrl(a: string, b: string): boolean {
  try {
    return new URL(a).href === new URL(b).href;
  } catch {
    return a === b;
  }
}

/** Finds the source entry an installed app follows. */
export function findSourceApp(
  app: AppRecord,
  sources: readonly ParsedSourceEntry[],
): { url: string; app: SourceApp } | undefined {
  const origin = app.origin;
  if (origin.kind === "source") {
    const entry = sources.find((s) => sameUrl(s.url, origin.sourceUrl));
    const id = origin.appBundleId || app.originalBundleId;
    const found = entry?.source.apps.find((a) => a.bundleIdentifier === id);
    if (entry && found) return { url: entry.url, app: found };
  }
  for (const s of sources) {
    const found = s.source.apps.find((a) => a.bundleIdentifier === app.originalBundleId);
    if (found) return { url: s.url, app: found };
  }
  return undefined;
}

/**
 * Apps with a newer version in a source. Apps installed from a source follow
 * that source; others are matched by their original bundle id. `channel` on
 * the app picks the SideStore track. `osVersions` (deviceId → iOS version)
 * skips versions the device can't run.
 */
export function findUpdates(
  apps: readonly AppRecord[],
  sources: readonly SourceInput[],
  opts: { osVersions?: Record<string, string> } = {},
): UpdateInfo[] {
  const parsed = parsedSources(sources);
  const out: UpdateInfo[] = [];
  for (const app of apps) {
    const match = findSourceApp(app, parsed);
    if (!match) continue;
    const latest = latestVersion(match.app, { channel: app.channel, osVersion: opts.osVersions?.[app.deviceId] });
    if (!latest || !app.version) continue;
    if (compareVersions(latest.version, app.version) > 0) {
      out.push({
        app,
        sourceUrl: match.url,
        sourceApp: match.app,
        current: app.version,
        latest,
        channel: app.channel,
      });
    }
  }
  return out;
}
