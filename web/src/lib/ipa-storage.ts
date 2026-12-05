// The IPA storage: a WebDAV folder the page keeps IPAs in, so it reinstalls
// an app (other entitlements, a refresh that needs a reinstall) without the
// file being picked again, and lists what is there to install. The relay's
// own (WISPProxy docs/storage.md: wispproxy --store, the a-Shell and Swift
// Playgrounds relays by default) is reached at http://storage.sideinstall.invalid/
// through the page's connection; any other WebDAV server the connection
// reaches works too. The engine makes the requests (davSend, davGet), so
// neither CORS nor mixed content applies. Off by default; a relay's link
// with store=relay turns the relay's on.

export type StorageSetting =
  | { kind: "off" }
  /** The relay's own storage. */
  | { kind: "relay" }
  /** A WebDAV folder: its URL, and Basic credentials if it asks for them (SECRET). */
  | { kind: "webdav"; url: string; user?: string; password?: string };

export const RELAY_STORAGE_URL = "http://storage.sideinstall.invalid/";

/** The folder's URL, ending in "/"; null when the storage is off or the URL is unusable. */
export function storageBase(s: StorageSetting | undefined): string | null {
  if (!s || s.kind === "off") return null;
  if (s.kind === "relay") return RELAY_STORAGE_URL;
  if (checkWebdavUrl(s.url)) return null;
  const url = s.url.trim();
  return url.endsWith("/") ? url : `${url}/`;
}

/** Why `url` can't be the storage's, as an i18n key; null when it can. */
export function checkWebdavUrl(url: string): "storage.url.empty" | "storage.url.bad" | null {
  const u = url.trim();
  if (!u) return "storage.url.empty";
  try {
    const parsed = new URL(u);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return "storage.url.bad";
    if (parsed.search || parsed.hash || parsed.username || parsed.password) return "storage.url.bad";
  } catch {
    return "storage.url.bad";
  }
  return null;
}

/** The request headers: Basic credentials when there are any. */
export function storageHeaders(s: StorageSetting | undefined): [string, string][] {
  if (s?.kind !== "webdav" || !s.user) return [];
  const bytes = new TextEncoder().encode(`${s.user}:${s.password ?? ""}`);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return [["Authorization", `Basic ${btoa(bin)}`]];
}

/** A file's URL in the folder (`name` as it is, unencoded). */
export function fileUrl(base: string, name: string): string {
  return base + encodeURIComponent(name);
}

/** One entry of a PROPFIND answer. */
export interface DavEntry {
  /** The last part of its path, decoded. */
  name: string;
  folder: boolean;
  size: number;
  /** As the server says it (an HTTP date); null when it doesn't. */
  modified: string | null;
}

const entity = (s: string) =>
  s.replace(/&(#x[0-9a-f]+|#\d+|amp|lt|gt|quot|apos);/gi, (_, e: string) => {
    const k = e.toLowerCase();
    if (k[0] === "#") return String.fromCodePoint(k[1] === "x" ? parseInt(k.slice(2), 16) : parseInt(k.slice(1), 10));
    return { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" }[k] ?? _;
  });

/** An element of DAV: under any prefix (servers write D:, d:, lp1: or none). */
const element = (name: string) => new RegExp(`<(?:[\\w.-]+:)?${name}\\b[^>]*?(?:/>|>([\\s\\S]*?)</(?:[\\w.-]+:)?${name}\\s*>)`, "i");

/**
 * The entries of a 207 multistatus answer, the folder asked about
 * included. A minimal reader: it takes DAV: elements by their local name
 * whatever their prefix.
 */
export function parseMultistatus(xml: string): DavEntry[] {
  const out: DavEntry[] = [];
  const responses = xml.matchAll(/<(?:[\w.-]+:)?response\b[^>]*>([\s\S]*?)<\/(?:[\w.-]+:)?response\s*>/gi);
  for (const [, body] of responses) {
    const href = entity(element("href").exec(body)?.[1]?.trim() ?? "");
    if (!href) continue;
    let path = href;
    try {
      path = new URL(href, "http://x/").pathname;
    } catch {
      // A bare path.
    }
    const parts = path.split("/").filter(Boolean);
    let name = parts[parts.length - 1] ?? "";
    try {
      name = decodeURIComponent(name);
    } catch {
      // Left as it is.
    }
    const type = element("resourcetype").exec(body)?.[0] ?? "";
    const size = Number(entity(element("getcontentlength").exec(body)?.[1]?.trim() ?? "0"));
    const modified = element("getlastmodified").exec(body)?.[1]?.trim();
    out.push({
      name,
      folder: /<(?:[\w.-]+:)?collection\b/i.test(type) || path.endsWith("/"),
      size: Number.isFinite(size) ? size : 0,
      modified: modified ? entity(modified) : null,
    });
  }
  return out;
}

/** The IPAs among a folder's entries: files ending in .ipa, not hidden. */
export function ipaEntries(entries: DavEntry[]): DavEntry[] {
  return entries.filter((e) => !e.folder && !e.name.startsWith(".") && /\.ipa$/i.test(e.name));
}

/** A file name the folder can take: no slashes, no control characters, no leading dot. */
export function safeName(name: string): string {
  const cleaned = name
    .replace(/[\u0000-\u001f\u007f/\\:]/g, "-")
    .replace(/^[.\s]+/, "")
    .trim();
  return cleaned || "app.ipa";
}

/**
 * Where to keep an IPA of `size` bytes picked as `fileName`: a file of
 * that name and size already there is taken as it (no upload); another
 * of that name gets " (2)", " (3)"… before ".ipa".
 */
export function storedName(fileName: string, size: number, present: DavEntry[]): { name: string; reuse: boolean } {
  let base = safeName(fileName);
  if (!/\.ipa$/i.test(base)) base += ".ipa";
  const stem = base.slice(0, -4);
  for (let n = 1; ; n++) {
    const name = n === 1 ? base : `${stem} (${n}).ipa`;
    const same = present.find((e) => !e.folder && e.name === name);
    if (!same) return { name, reuse: false };
    if (same.size === size) return { name, reuse: true };
  }
}

/** The setting as stored, or off. */
export function sanitizeStorage(x: unknown): StorageSetting {
  if (typeof x !== "object" || x === null) return { kind: "off" };
  const o = x as Record<string, unknown>;
  if (o.kind === "relay") return { kind: "relay" };
  if (o.kind === "webdav" && typeof o.url === "string") {
    const s: StorageSetting = { kind: "webdav", url: o.url };
    if (typeof o.user === "string" && o.user) s.user = o.user;
    if (typeof o.password === "string" && o.password) s.password = o.password;
    return s;
  }
  return { kind: "off" };
}

/** Whether a relay's link (#/settings?relay=…&store=relay) turns its storage on. */
export function linkTurnsStorageOn(link: string): boolean {
  const hash = link.includes("#") ? link.slice(link.indexOf("#")) : link;
  const q = hash.indexOf("?");
  return q >= 0 && new URLSearchParams(hash.slice(q + 1)).get("store") === "relay";
}
