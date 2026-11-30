// "192.168.1.23", "192.168.1.23:50891", "2001:db8::1" or "[2001:db8::1]:50891"
// → address and port. The pairing
// helper's address: helpers on other devices (an iOS app that relays TCP,
// say) may listen on another port.

export interface HostPort {
  host: string;
  port: number;
}

export function parseHostPort(text: string, defaultPort: number): HostPort | null {
  const t = text.trim();
  let host: string;
  let portText: string | undefined;
  const v4 = /^(\d{1,3}(?:\.\d{1,3}){3})(?::(\d{1,5}))?$/.exec(t);
  const v6 = /^\[([0-9a-f:.]+)\](?::(\d{1,5}))?$/i.exec(t);
  if (v4) {
    if (v4[1].split(".").some((n) => Number(n) > 255)) return null;
    [host, portText] = [v4[1], v4[2]];
  } else if (v6 && isIpv6(v6[1])) {
    [host, portText] = [v6[1], v6[2]];
  } else if (isIpv6(t)) {
    // A bare IPv6 address: no port (that needs the brackets).
    host = t;
  } else {
    return null;
  }
  const port = portText === undefined ? defaultPort : Number(portText);
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  return { host, port };
}

/** "[host]:port" for IPv6, "host:port" otherwise; just the host on the default port. */
export function formatHostPort(hp: HostPort, defaultPort: number): string {
  const host = hp.host.includes(":") ? `[${hp.host}]` : hp.host;
  return hp.port === defaultPort ? hp.host : `${host}:${hp.port}`;
}

function isIpv6(s: string): boolean {
  if (!/^[0-9a-f:.]+$/i.test(s) || !s.includes(":")) return false;
  const doubles = s.split("::").length - 1;
  if (doubles > 1) return false;
  const groups = s.split(":").filter((g) => g !== "");
  const v4Tail = groups.length && groups[groups.length - 1].includes(".");
  const max = v4Tail ? 7 : 8;
  return groups.length <= max && (doubles === 1 || groups.length === max) && groups.every((g) => (g.includes(".") ? /^\d{1,3}(\.\d{1,3}){3}$/.test(g) : /^[0-9a-f]{1,4}$/i.test(g)));
}
