// Helpers for Settings › Network debug: showing received bytes, turning
// what was typed into bytes to send, and reading targets and header lines.

const PRINTABLE = /^[\t\n\r\x20-\x7e -￿]*$/;

/** Received bytes for a log: the text when it is printable UTF-8, else hex. */
export function showBytes(data: Uint8Array): string {
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(data);
    if (PRINTABLE.test(text)) return text.replace(/\r\n/g, "\n").replace(/\r/g, "\\r");
  } catch {
    // not UTF-8
  }
  return hex(data);
}

export function hex(data: Uint8Array): string {
  return Array.from(data, (b) => b.toString(16).padStart(2, "0")).join(" ");
}

/** "de ad be ef", "DEADBEEF", "0xde,0xad" → bytes; null if it isn't hex. */
export function parseHex(text: string): Uint8Array | null {
  const clean = text.replace(/0x/gi, "").replace(/[\s,:]/g, "");
  if (clean.length % 2 !== 0 || !/^[0-9a-f]*$/i.test(clean)) return null;
  return Uint8Array.from(clean.match(/../g) ?? [], (h) => parseInt(h, 16));
}

export type LineEnding = "" | "\n" | "\r\n";

/** What to send: the text plus a line ending, or the hex as bytes (no ending). */
export function encodeMessage(text: string, mode: "text" | "hex", ending: LineEnding): Uint8Array | null {
  if (mode === "hex") return parseHex(text);
  return new TextEncoder().encode(text + ending);
}

/** "Name: value" per line → [name, value][]; blank lines are skipped. Throws on a line without a colon. */
export function parseHeaderLines(text: string): [string, string][] {
  const out: [string, string][] = [];
  text.split(/\r?\n/).forEach((line, i) => {
    if (!line.trim()) return;
    const at = line.indexOf(":");
    if (at <= 0) throw new Error(`header line ${i + 1}: expected "Name: value"`);
    out.push([line.slice(0, at).trim(), line.slice(at + 1).trim()]);
  });
  return out;
}

export interface Target {
  host: string;
  /** 0 when none was given. */
  port: number;
}

/** An IPv4 or IPv6 literal (not a name). */
export function isIpLiteral(host: string): boolean {
  return /^\d{1,3}(\.\d{1,3}){3}$/.test(host) || (/^[0-9a-f:.]+$/i.test(host) && host.includes(":"));
}

/**
 * "host", "host:port", "1.2.3.4:80", "[fd7a::1]:22", "2001:db8::1" → host and port. The
 * host may be a name (a tailnet machine name, a DNS name). Null when it
 * can't be read or the port is out of range.
 */
export function parseTarget(text: string): Target | null {
  const s = text.trim();
  let host: string;
  let portText: string | undefined;
  const v6 = /^\[([0-9a-f:.]+)\](?::(\d+))?$/i.exec(s);
  if (v6) {
    host = v6[1];
    portText = v6[2];
  } else if (/^[0-9a-f]*:[0-9a-f:.]*$/i.test(s) && (s.match(/:/g) ?? []).length >= 2) {
    // A bare IPv6 address (no port: that needs the brackets).
    host = s;
  } else {
    const m = /^([a-z0-9.-]+)(?::(\d+))?$/i.exec(s);
    if (!m) return null;
    host = m[1];
    portText = m[2];
  }
  if (!host || host.startsWith(".") || host.endsWith("-")) return null;
  const port = portText === undefined ? 0 : Number(portText);
  if (!Number.isInteger(port) || port < 0 || port > 65535 || (portText !== undefined && port === 0)) return null;
  return { host, port };
}
