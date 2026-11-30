#!/usr/bin/env node
// Development-only WebSocket -> TCP bridge (spike S1). Not shipped.
//
// The page opens   ws://127.0.0.1:<port>/tcp?host=<ip>&port=<n>
// The bridge dials that TCP address and then relays binary frames both ways.
// It answers with a text frame "ok" once the TCP connection is up, or closes
// the WebSocket with one of these codes:
//   4001 refused  4002 timeout  4003 blocked  4004 unreachable  4005 other
//
// Safety: by default listens on 127.0.0.1 only, accepts pages from localhost
// only, and dials only the hosts and ports given on the command line.
// --lan (for testing from a phone on the same Wi-Fi) also listens on the LAN
// and accepts pages served from this machine's own addresses.
// --allow-subnet allows any address in this machine's own IPv4 subnets
// (the LAN pairing helper on this Mac, and the iPhone once it's paired).
// M0 replaces this with a Wisp server (see docs/testing.md).

import net from "node:net";
import os from "node:os";
import { WebSocketServer } from "ws";

function usage() {
  console.error(
    "usage: node bridge.mjs (--allow <ip>[,<ip>...] | --allow-subnet) [--lan] [--ports 49152-65535] [--listen 8787]\n" +
      "example: node bridge.mjs --allow 192.168.1.23\n" +
      "         node bridge.mjs --lan --allow-subnet",
  );
  process.exit(2);
}

function parseArgs(argv) {
  const opts = { allow: [], allowSubnet: false, lan: false, ports: [49152, 65535], listen: 8787 };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const next = () => argv[++i] ?? usage();
    if (arg === "--allow") opts.allow.push(...next().split(",").map((s) => s.trim()).filter(Boolean));
    else if (arg === "--ports") {
      const [lo, hi] = next().split("-").map(Number);
      opts.ports = [lo, hi ?? lo];
    } else if (arg === "--listen") opts.listen = Number(next());
    else if (arg === "--lan") opts.lan = true;
    else if (arg === "--allow-subnet") opts.allowSubnet = true;
    else usage();
  }
  if (opts.allow.length === 0 && !opts.allowSubnet) usage();
  if (!opts.allow.every((h) => net.isIP(h))) {
    console.error("--allow takes IP addresses only");
    process.exit(2);
  }
  return opts;
}

const opts = parseArgs(process.argv.slice(2));

/** This machine's IPv4 interfaces (not loopback): address and netmask. */
function ownIpv4() {
  return Object.values(os.networkInterfaces())
    .flat()
    .filter((i) => i && i.family === "IPv4" && !i.internal);
}

function toInt(ip) {
  return ip.split(".").reduce((n, part) => (n << 8) + Number(part), 0) >>> 0;
}

function inOwnSubnet(host) {
  if (net.isIPv4(host) === false) return false;
  return ownIpv4().some((i) => ((toInt(i.address) ^ toInt(host)) & toInt(i.netmask)) === 0);
}

function hostAllowed(host) {
  return opts.allow.includes(host) || (opts.allowSubnet && inOwnSubnet(host));
}

function originAllowed(origin) {
  if (origin === undefined || LOCAL_ORIGIN.test(origin)) return true;
  if (!opts.lan) return false;
  try {
    const { hostname } = new URL(origin);
    return ownIpv4().some((i) => i.address === hostname);
  } catch {
    return false;
  }
}
const CONNECT_TIMEOUT_MS = 8000;
const LOCAL_ORIGIN = /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/;

const CLOSE = { refused: 4001, timeout: 4002, blocked: 4003, unreachable: 4004, other: 4005 };

function closeCodeFor(err) {
  switch (err.code) {
    case "ECONNREFUSED":
      return [CLOSE.refused, "refused"];
    case "ETIMEDOUT":
      return [CLOSE.timeout, "timeout"];
    case "EHOSTUNREACH":
    case "ENETUNREACH":
      return [CLOSE.unreachable, "unreachable"];
    default:
      return [CLOSE.other, String(err.code ?? err.message).slice(0, 100)];
  }
}

const wss = new WebSocketServer({
  host: opts.lan ? "0.0.0.0" : "127.0.0.1",
  port: opts.listen,
  verifyClient: ({ origin }) => {
    const ok = originAllowed(origin);
    if (!ok) console.log(`refused page from ${origin}`);
    return ok;
  },
});

wss.on("connection", (ws, req) => {
  const url = new URL(req.url, "http://bridge");
  const host = url.searchParams.get("host") ?? "";
  const port = Number(url.searchParams.get("port"));
  const tag = `${host}:${port}`;

  if (url.pathname !== "/tcp" || !hostAllowed(host) || !(port >= opts.ports[0] && port <= opts.ports[1])) {
    console.log(`blocked ${tag}`);
    ws.close(CLOSE.blocked, "blocked");
    return;
  }

  const sock = net.connect({ host, port });
  sock.setNoDelay(true);
  const timer = setTimeout(() => {
    sock.destroy();
    ws.close(CLOSE.timeout, "timeout");
  }, CONNECT_TIMEOUT_MS);

  let open = false;
  sock.on("connect", () => {
    clearTimeout(timer);
    open = true;
    console.log(`open ${tag}`);
    ws.send("ok");
  });
  sock.on("data", (data) => {
    if (ws.readyState === ws.OPEN) ws.send(data, { binary: true });
  });
  sock.on("error", (err) => {
    clearTimeout(timer);
    if (!open) {
      const [code, reason] = closeCodeFor(err);
      console.log(`fail ${tag} ${reason}`);
      ws.close(code, reason);
    } else {
      ws.close(1011, "tcp error");
    }
  });
  sock.on("close", () => {
    if (open) console.log(`close ${tag}`);
    if (ws.readyState === ws.OPEN) ws.close(1000, "tcp closed");
  });

  ws.on("message", (data, isBinary) => {
    if (isBinary && open) sock.write(data);
  });
  ws.on("close", () => sock.destroy());
});

wss.on("listening", () => {
  const where = opts.lan ? ["127.0.0.1", ...ownIpv4().map((i) => i.address)] : ["127.0.0.1"];
  const allowed = [...opts.allow, ...(opts.allowSubnet ? ownIpv4().map((i) => `${i.address}/${i.netmask}`) : [])];
  console.log(`dev bridge on ${where.map((h) => `ws://${h}:${opts.listen}/tcp`).join(" ")}`);
  console.log(`  allow ${allowed.join(", ")}  ports ${opts.ports.join("-")}`);
});
