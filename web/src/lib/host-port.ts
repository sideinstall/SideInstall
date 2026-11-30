// "192.168.1.23" or "192.168.1.23:50891" → address and port. The pairing
// helper's address: helpers on other devices (an iOS app that relays TCP,
// say) may listen on another port.

export interface HostPort {
  host: string;
  port: number;
}

export function parseHostPort(text: string, defaultPort: number): HostPort | null {
  const m = /^(\d{1,3}(?:\.\d{1,3}){3})(?::(\d{1,5}))?$/.exec(text.trim());
  if (!m) return null;
  if (m[1].split(".").some((n) => Number(n) > 255)) return null;
  const port = m[2] === undefined ? defaultPort : Number(m[2]);
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  return { host: m[1], port };
}
