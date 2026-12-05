/// <reference lib="webworker" />
// engine Worker: hosts the Rust core (siw-engine), the dialers (Wisp,
// tailscale-web, dev bridge) and one cached session per iPhone.

import init, {
  DeviceSession,
  appleAppIds,
  appleCertificates,
  appleRevokeCertificate,
  appleSignIn,
  appleSignOut,
  appleTeams,
  fetchBytes,
  davGet,
  davSend,
  fetchText,
  findPairingPort,
  generateTestPairingFile,
  httpDebug,
  initLogging,
  inspectIpa,
  entitlementTable,
  entitlementView,
  inspectPairingFile,
  openDeviceSession,
  pairPackets,
  pairPrepare,
  pairRaw,
  decodeQr,
  encodeQr,
  s1Connect,
  version,
  type JsDialer,
  type JsSocket,
} from "../engine-pkg/siw_engine";
import { bridgeDialer } from "./bridge-dialer";
import { portTransport, wispDialer, wispDialerOver, type WispDialer, type WispUdpSocket } from "./wisp-dialer";
import * as tailscale from "./tailscale-dialer";
import type {
  Announce,
  DeviceTarget,
  Endpoints,
  EngineEvent,
  EngineRequest,
  EngineResponse,
  SecondFactorAnswer,
  TailscaleStatus,
} from "../engine-client/protocol";
import type { ConnectionSettings } from "../state/types";

declare const self: DedicatedWorkerGlobalScope;

function emit(event: EngineEvent) {
  self.postMessage(event);
}

(globalThis as { __siwLog?: (line: string) => void }).__siwLog = (line) => emit({ type: "log", line });

const ready = (async () => {
  await init();
  initLogging(false);
  emit({ type: "log", line: `engine ${version()} ready` });
})();

// ---------------------------------------------------------------- dialers

let connection: ConnectionSettings | null = null;
const wispDialers = new Map<string, WispDialer>();
let tailscaleStarted = false;

function codeError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

/** A relay link for its WebRTC entry ("…?relay=ip:port,…&rtc=ufrag.pwd.fingerprint"), not a ws(s):// URL. */
export function isRtcLink(url: string): boolean {
  return /[?&#]relay=/.test(url) && /[?&]rtc=/.test(url);
}

// The main thread opens WebRTC connections (RTCPeerConnection exists only
// there) and hands each data channel over as a MessagePort.
let nextRtcRequest = 1;
const rtcRequests = new Map<number, { resolve: (port: MessagePort) => void; reject: (e: Error) => void }>();

function requestRtcPort(link: string): Promise<MessagePort> {
  const requestId = nextRtcRequest++;
  return new Promise<MessagePort>((resolve, reject) => {
    rtcRequests.set(requestId, { resolve, reject });
    emit({ type: "rtcOpen", requestId, link });
  });
}

function wisp(url: string): WispDialer {
  let d = wispDialers.get(url);
  if (!d) {
    d = isRtcLink(url)
      ? wispDialerOver(async () => portTransport(await requestRtcPort(url)), "the relay (WebRTC)")
      : wispDialer(url);
    wispDialers.set(url, d);
  }
  return d;
}

/** The Wisp relay the connection settings name, if any. */
function currentWisp(): WispDialer | null {
  if (connection?.mode === "wisp" && connection.wispUrl) return wisp(connection.wispUrl);
  return null;
}

/** The dialer for everything: the iPhone, Apple, downloads. */
function dialer(): JsDialer {
  if (!connection) throw codeError("no_connection", "No connection set up: Settings › Connection.");
  switch (connection.mode) {
    case "wisp":
      if (!connection.wispUrl) throw codeError("no_connection", "Set the relay URL in Settings › Connection.");
      return wisp(connection.wispUrl);
    case "tailscale":
      if (!tailscaleStarted) throw codeError("no_connection", "Tailscale isn't connected: Settings › Connection.");
      return tailscale.tailscaleDialer();
  }
}

function tailscaleStatus(): TailscaleStatus {
  const s = tailscale.status();
  const exitNodes = tailscaleStarted
    ? tailscale.listExitNodes().map((n) => ({
        id: n.id,
        hostName: n.hostName,
        dnsName: n.dnsName,
        tailscaleIP: n.tailscaleIP,
        online: n.online,
        active: n.active,
      }))
    : [];
  return {
    ...s,
    exitNodes,
    peers: tailscaleStarted ? tailscale.listPeers() : [],
    subnetRoutes: tailscaleStarted ? tailscale.listSubnetRoutes() : [],
  };
}

async function startTailscale(): Promise<TailscaleStatus> {
  if (!connection) throw codeError("no_connection", "No connection set up.");
  if (!tailscaleStarted) {
    // The node key lives in StateV1 (encrypted by the vault when set), not
    // in a second plain copy: memory only here, every change sent to the page.
    const storage = await tailscale.openNodeStateStorage({
      dbName: null,
      initial: connection.tailscale.nodeState ?? {},
      onChange: (nodeState) => emit({ type: "tailscale", event: { nodeState } }),
    });
    await tailscale.initTailscale({
      controlUrl: connection.tailscale.controlUrl || undefined,
      hostname: "sideinstall-web",
      storage,
      // Subnet routes reach the iPhone's LAN address through a router on its network.
      acceptRoutes: true,
      exitNode: connection.tailscale.exitNode || undefined,
      onLoginUrl: (url: string) => emit({ type: "tailscale", event: { loginUrl: url } }),
      onState: (state) => emit({ type: "tailscale", event: { state } }),
    });
    tailscaleStarted = true;
  }
  return tailscaleStatus();
}

// ---------------------------------------------------------------- devices

const sessions = new Map<string, { session: DeviceSession; host: string; port: number }>();

function decodeBase64(text: string): Uint8Array {
  const bin = atob(text);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

async function session(target: DeviceTarget): Promise<DeviceSession> {
  const cached = sessions.get(target.deviceId);
  if (cached && cached.host === target.host && cached.port === target.port) return cached.session;
  cached?.session.free();
  sessions.delete(target.deviceId);
  const s = await openDeviceSession(dialer(), target.host, target.port, decodeBase64(target.pairingFile));
  sessions.set(target.deviceId, { session: s, host: target.host, port: target.port });
  return s;
}

/** Runs `fn` on the device's session; a failure drops the session so the next call reconnects. */
async function withSession<T>(target: DeviceTarget, fn: (s: DeviceSession) => Promise<T>): Promise<T> {
  const s = await session(target);
  try {
    return await fn(s);
  } catch (e) {
    const cached = sessions.get(target.deviceId);
    if (cached?.session === s) {
      sessions.delete(target.deviceId);
      try {
        s.free();
      } catch {
        // Still in use by a call that's ending.
      }
    }
    throw e;
  }
}

function progress(op: string) {
  return (json: string) => emit({ type: "progress", op, event: JSON.parse(json) });
}

// ---------------------------------------------------------------- network debug

// Settings › Network debug: netcat sessions over the current connection.
// Each session has its connections (one when it connected out, any number
// when it listens) and, when listening, the listener.
interface NetSession {
  sockets: Map<number, JsSocket>;
  listener?: { close(): void };
  nextConn: number;
}
const netSessions = new Map<string, NetSession>();

function netSession(id: string): NetSession {
  let s = netSessions.get(id);
  if (!s) {
    s = { sockets: new Map(), nextConn: 1 };
    netSessions.set(id, s);
  }
  return s;
}

function addConnection(session: string, sock: JsSocket): number {
  const s = netSession(session);
  const conn = s.nextConn++;
  s.sockets.set(conn, sock);
  void pump(session, conn, sock);
  return conn;
}

/** Forwards what a connection receives to the page until it ends. */
async function pump(session: string, conn: number, sock: JsSocket) {
  let error: string | undefined;
  try {
    for (;;) {
      const data = await sock.read();
      if (!data) break;
      emit({ type: "net", event: { session, conn, kind: "data", data } });
    }
  } catch (e) {
    error = String((e as Error)?.message ?? e);
  }
  netSessions.get(session)?.sockets.delete(conn);
  emit({ type: "net", event: { session, conn, kind: "closed", error } });
}

function closeNetSession(id: string) {
  const s = netSessions.get(id);
  if (!s) return;
  netSessions.delete(id);
  s.listener?.close();
  for (const sock of s.sockets.values()) sock.close();
}

/** The iPhone gets 10 minutes to connect, as in the engine (pair_host.rs). */
const WAIT_DEVICE_MS = 10 * 60_000;
const MDNS_GROUP = "224.0.0.251";

/**
 * Wireless Pair › Direct: the page's own connection does the two
 * jobs. It listens for the iPhone on the page's address and sends the
 * announcement to the mDNS group every 2 s; the connection it accepts goes
 * to the engine as it is (pairRaw). Today only Tailscale can listen, and a
 * stock client doesn't put multicast on the iPhone's LAN: this is for a
 * connection that does (a modified client, a Wisp relay on that LAN that can
 * listen, a local VPN of our own).
 */
async function pairDirect(hostName: string, announce: Announce): Promise<string> {
  const relay = currentWisp();
  if (relay) return pairDirectWisp(relay, hostName, announce);
  if (announce.mode === "unicast") {
    throw codeError("unsupported", "Tailscale in the page can't send to the iPhone's Wi-Fi address: announce to the mDNS group, or pair through a relay on the iPhone's Wi-Fi.");
  }
  if (connection?.mode !== "tailscale" || !tailscaleStarted) {
    throw codeError("unsupported", "Direct pairing needs a connection that can listen for the iPhone: a Wisp relay with the socket extension, or Tailscale (Settings › Connection).");
  }
  const onEvent = (json: string) => emit({ type: "pairing", event: JSON.parse(json) });
  let take: ((sock: JsSocket) => void) | null = null;
  const iphone = new Promise<JsSocket>((resolve) => (take = resolve));
  const listener = await tailscale.listen(0, (sock) => {
    // One iPhone: later connections aren't this pairing's.
    if (take) {
      take(sock);
      take = null;
    } else sock.close();
  });
  let udp: JsSocket | null = null;
  let timer: ReturnType<typeof setInterval> | undefined;
  let goodbye: Uint8Array | null = null;
  try {
    const address = tailscaleStatus().ipv4;
    if (!address) throw codeError("unsupported", "This page has no tailnet IPv4 address yet.");
    const prepared = JSON.parse(pairPrepare(hostName, address, listener.port)) as { identity: string; announce: string; goodbye: string };
    const announce = decodeBase64(prepared.announce);
    goodbye = decodeBase64(prepared.goodbye);
    try {
      udp = await tailscale.dialUdp(MDNS_GROUP, 5353);
      await udp.write(announce);
    } catch (e) {
      throw codeError("mdns_failed", `Couldn't send the mDNS announcement through this connection: ${e instanceof Error ? e.message : String(e)}`);
    }
    const sock = udp;
    timer = setInterval(() => void sock.write(announce).catch(() => {}), 2000);
    onEvent(JSON.stringify({ stage: "advertising", helper: "direct", hostName }));
    const accepted = await withTimeout(iphone, WAIT_DEVICE_MS, "the iPhone");
    clearInterval(timer);
    return await pairRaw({ dial: async () => accepted }, prepared.identity, address, listener.port, "", onEvent);
  } finally {
    clearInterval(timer);
    if (udp) {
      if (goodbye) await udp.write(goodbye).catch(() => {});
      udp.close();
    }
    listener.close();
  }
}

/** Where the iPhone connects when the relay can have that port. */
const DEVICE_PORT = 50890;
/** Seconds a relay-sent announcement holds (it is repeated every second or two). */
const ANNOUNCE_TTL = 120;
/** How often an announcement is sent again: iOS takes a unicast one only within 2 s of asking. */
const BROADCAST_EVERY_MS = 2000;
const UNICAST_EVERY_MS = 1000;

const IPV4 = /^\d{1,3}(\.\d{1,3}){3}$/;

/**
 * The two ends of `relay`'s session (STATUS `session`), with the prefix of
 * the relay's address from INTERFACES when it lists it. A relay without
 * `session` (before WISPProxy 0.3) still gives the address the page came
 * in on, from INTERFACES' "arrived".
 */
async function endpointsOf(relay: WispDialer): Promise<Endpoints> {
  const out: Endpoints = { relay: true, relayIp: null, peerIp: null, relayPrefix: null };
  if (await relay.hasInfo().catch(() => false)) {
    const session = (await relay.status().catch(() => null))?.session;
    out.relayIp = typeof session?.relay_ip === "string" ? session.relay_ip : null;
    out.peerIp = typeof session?.peer_ip === "string" ? session.peer_ip : null;
  }
  if (await relay.hasSockets().catch(() => false)) {
    const list = await relay.interfaces().catch(() => []);
    for (const iface of list) {
      for (const cidr of iface.addrs) {
        const [ip, prefix] = cidr.split("/");
        if (!IPV4.test(ip)) continue;
        if (out.relayIp ? ip === out.relayIp : iface.arrived) {
          out.relayIp = ip;
          out.relayPrefix = Number(prefix) || null;
        }
      }
    }
  }
  return out;
}

/**
 * Direct through a Wisp relay with the socket extension: the relay's host
 * listens for the iPhone and sends the announcement, through generic listen
 * and UDP operations its rules allow. "broadcast": to the mDNS group on
 * each of its LAN interfaces, each with that interface's own address.
 * "unicast": to the iPhone's Wi-Fi address (`announce.target`), with the
 * relay's address on this connection (STATUS `session`) in it, so it works
 * from a relay that can't send multicast or list its interfaces (iSH).
 */
async function pairDirectWisp(relay: WispDialer, hostName: string, announce: Announce): Promise<string> {
  const onEvent = (json: string) => emit({ type: "pairing", event: JSON.parse(json) });
  if (!(await relay.hasSockets())) {
    throw codeError("unsupported", "This relay can't listen or send UDP: it needs WISPProxy with the socket extension and allow.listen / allow.udp rules.");
  }
  const unicast = announce.mode === "unicast";
  const target = announce.target?.trim() ?? "";
  if (unicast && !IPV4.test(target)) {
    throw codeError("no_target", "Unicast announcing needs the iPhone's Wi-Fi IPv4 address.");
  }
  // Where each announcement goes, and the relay's address it names.
  let sends: Array<{ name: string; address: string; dest: string }>;
  if (unicast) {
    const ends = await endpointsOf(relay);
    if (!ends.relayIp || !IPV4.test(ends.relayIp)) {
      throw codeError("no_relay_ip", "The relay didn't say its address on this connection (it needs WISPProxy 0.3 or later, or the Swift relay of the same time): announce to the mDNS group instead.");
    }
    sends = [{ name: "", address: ends.relayIp, dest: target }];
  } else {
    const usable = (await relay.interfaces())
      .filter((i) => i.lan)
      .map((i) => ({
        name: i.name,
        arrived: i.arrived === true,
        ipv4: i.addrs.map((a) => a.split("/")[0]).filter((a) => IPV4.test(a)),
      }))
      .filter((i) => i.ipv4.length > 0);
    if (usable.length === 0) throw codeError("no_lan", "The relay's host has no LAN interface (up, multicast, with a private IPv4) to announce on.");
    // The network this page came in from is the iPhone's (when the page runs
    // on it): announce there only. Otherwise (a tailnet, a reverse proxy) on
    // every LAN interface.
    const arrived = usable.filter((i) => i.arrived);
    sends = (arrived.length > 0 ? arrived : usable).map((i) => ({ name: i.name, address: i.ipv4[0], dest: MDNS_GROUP }));
  }

  const listener = await relay.listen("", DEVICE_PORT).catch(() => relay.listen("", 0));
  const sockets: Array<{ udp: WispUdpSocket; dest: string; announce: Uint8Array; goodbye: Uint8Array }> = [];
  let timer: ReturnType<typeof setInterval> | undefined;
  try {
    const prepared = JSON.parse(pairPrepare(hostName, sends[0].address, listener.port)) as { identity: string };
    for (const send of sends) {
      // A short TTL: if this page is closed, nothing sends the goodbye.
      const packets = JSON.parse(pairPackets(prepared.identity, send.address, listener.port, ANNOUNCE_TTL)) as {
        announce: string;
        goodbye: string;
      };
      const udp = await relay.udp("", 0);
      if (!unicast) {
        udp.setMulticastInterface(send.name);
        udp.setMulticastTtl(255);
      }
      sockets.push({ udp, dest: send.dest, announce: decodeBase64(packets.announce), goodbye: decodeBase64(packets.goodbye) });
    }
    const announceAll = () => Promise.all(sockets.map((s) => s.udp.sendTo(s.dest, 5353, s.announce)));
    try {
      await announceAll();
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      throw codeError(
        "mdns_failed",
        unicast
          ? `The relay didn't send the announcement to ${target}:5353 (its rules must allow UDP to local addresses on port 5353: WISPProxy 0.3's pairing template does): ${why}`
          : `The relay didn't send the mDNS announcement: ${why}`,
      );
    }
    timer = setInterval(() => void announceAll().catch(() => {}), unicast ? UNICAST_EVERY_MS : BROADCAST_EVERY_MS);
    emit({
      type: "log",
      line: unicast
        ? `announcing to ${target}:5353 every second, as ${sends[0].address}; the iPhone connects to port ${listener.port}`
        : `announcing on the relay's ${sends.map((s) => s.name).join(", ")}; the iPhone connects to port ${listener.port}`,
    });
    onEvent(JSON.stringify({ stage: "advertising", helper: "relay", hostName }));
    const accepted = await withTimeout(listener.accept(), WAIT_DEVICE_MS, "the iPhone");
    clearInterval(timer);
    listener.close();
    return await pairRaw({ dial: async () => accepted.socket }, prepared.identity, accepted.address, listener.port, accepted.address, onEvent);
  } finally {
    clearInterval(timer);
    for (const s of sockets) {
      await s.udp.sendTo(s.dest, 5353, s.goodbye).catch(() => {});
      s.udp.close();
    }
    listener.close();
  }
}

function withTimeout<T>(p: Promise<T>, ms: number, what: string): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(codeError("timeout", `${what}: no answer in ${Math.round(ms / 1000)} s`)), ms);
    p.then(
      (v) => {
        clearTimeout(timer);
        resolve(v);
      },
      (e) => {
        clearTimeout(timer);
        reject(e);
      },
    );
  });
}

// ---------------------------------------------------------------- prompts

let nextPrompt = 1;
const prompts = new Map<number, (answer: string) => void>();

/** For siw-apple: asks the page and resolves with the answer JSON. */
function askUser(promptJson: string): Promise<string> {
  const promptId = nextPrompt++;
  return new Promise((resolve) => {
    prompts.set(promptId, resolve);
    emit({ type: "prompt", promptId, prompt: JSON.parse(promptJson) });
  });
}

function answer(promptId: number, a: SecondFactorAnswer) {
  const resolve = prompts.get(promptId);
  prompts.delete(promptId);
  resolve?.(JSON.stringify(a));
}

// ---------------------------------------------------------------- requests

async function handle(req: EngineRequest): Promise<unknown> {
  switch (req.method) {
    case "version":
      return version();
    case "setVerbose":
      initLogging(req.params.verbose);
      return null;
    case "configureConnection": {
      const key = (c: ConnectionSettings | null) =>
        c ? JSON.stringify({ ...c, tailscale: { ...c.tailscale, nodeState: undefined } }) : "";
      const changed = key(connection) !== key(req.params.connection);
      connection = req.params.connection;
      if (changed) {
        for (const { session: s } of sessions.values()) s.free();
        sessions.clear();
      }
      return null;
    }
    case "tailscaleStart":
      return startTailscale();
    case "tailscaleStatus":
      return tailscaleStatus();
    case "cancelNetwork":
      // The page's Cancel: every connection fails now, so whatever waits on one ends.
      tailscale.cancelAll();
      for (const d of wispDialers.values()) d.cancel();
      return null;
    case "tailscaleSetExitNode":
      await tailscale.setExitNode(req.params.id);
      return tailscaleStatus();
    case "tailscalePing": {
      if (!tailscaleStarted) throw codeError("no_connection", "Tailscale isn't connected: Settings › Connection.");
      const r = await tailscale.ping(req.params.addr);
      return {
        alive: r.alive,
        rttMs: r.rttMs,
        nodeName: r.nodeName ?? "",
        nodeIP: r.nodeIP ?? "",
        endpoint: r.endpoint ?? "",
        derpRegionCode: r.derpRegionCode ?? "",
        err: r.err ?? "",
      };
    }
    case "icmpEcho": {
      if (!tailscaleStarted) throw codeError("no_connection", "ICMP needs Tailscale (Settings › Connection).");
      const { host, ttl, timeoutMs, seq } = req.params;
      return tailscale.icmpEcho(host, ttl, timeoutMs, seq);
    }
    case "udpProbe": {
      if (!tailscaleStarted) throw codeError("no_connection", "Traceroute needs Tailscale (Settings › Connection).");
      const { host, port, ttl, timeoutMs } = req.params;
      return tailscale.udpProbe(host, port, ttl, timeoutMs);
    }
    case "tcpPing": {
      const { host, port, timeoutMs } = req.params;
      const started = performance.now();
      const sock = await withTimeout(dialer().dial(host, port), timeoutMs, `${host}:${port}`);
      const ms = performance.now() - started;
      sock.close();
      return { ms };
    }
    case "netConnect": {
      const { session, host, port, proto } = req.params;
      closeNetSession(session);
      const started = performance.now();
      let sock: JsSocket;
      if (proto === "udp") {
        if (connection?.mode !== "tailscale" || !tailscaleStarted) {
          throw codeError("unsupported", "UDP needs Tailscale (Settings › Connection): WISPProxy has UDP streams turned off.");
        }
        sock = await tailscale.dialUdp(host, port);
      } else {
        sock = await dialer().dial(host, port);
      }
      const ms = performance.now() - started;
      return { conn: addConnection(session, sock), ms };
    }
    case "netListen": {
      const { session, port } = req.params;
      if (connection?.mode !== "tailscale" || !tailscaleStarted) {
        throw codeError("unsupported", "Listening needs Tailscale (Settings › Connection): a Wisp relay can't accept connections for the page.");
      }
      closeNetSession(session);
      const s = netSession(session);
      const listener = await tailscale.listen(port, (sock) => {
        const conn = addConnection(session, sock);
        emit({ type: "net", event: { session, conn, kind: "accepted" } });
      });
      s.listener = listener;
      return { address: `${tailscaleStatus().ipv4 ?? "?"}:${listener.port}` };
    }
    case "netSend": {
      const sock = netSessions.get(req.params.session)?.sockets.get(req.params.conn);
      if (!sock) throw codeError("closed", "That connection is closed.");
      await sock.write(req.params.data);
      return null;
    }
    case "netClose":
      closeNetSession(req.params.session);
      return null;
    case "httpDebug": {
      const { session, method, url, headers, body } = req.params;
      const onTrace = (kind: string, line: string) =>
        emit({ type: "net", event: { session, kind: "trace", line: `${kind} ${line}` } });
      return JSON.parse(await httpDebug(dialer(), method, url, JSON.stringify(headers), body, onTrace));
    }
    case "inspectPairingFile":
      return JSON.parse(inspectPairingFile(req.params.bytes));
    case "generateTestPairingFile":
      return generateTestPairingFile();
    case "s1Connect": {
      const { bridgeUrl, host, port, bytes } = req.params;
      const d = bridgeUrl ? bridgeDialer(bridgeUrl) : dialer();
      return JSON.parse(await s1Connect(d, host, port, bytes));
    }
    case "pairViaRelay": {
      // Its own connection, beside the page's: a pairing relay connects nowhere for us.
      const { link, hostName, announce } = req.params;
      const relay = wispDialerOver(async () => portTransport(await requestRtcPort(link)), "the pairing relay (WebRTC)");
      try {
        return JSON.parse(await pairDirectWisp(relay, hostName, announce ?? { mode: "broadcast" }));
      } finally {
        relay.cancel();
      }
    }
    case "pairPrepare": {
      const { hostName, address, devicePort } = req.params;
      return JSON.parse(pairPrepare(hostName, address, devicePort));
    }
    case "pairRaw": {
      const { identity, host, port } = req.params;
      const onEvent = (json: string) => emit({ type: "pairing", event: JSON.parse(json) });
      return JSON.parse(await pairRaw(dialer(), identity, host, port, "", onEvent));
    }
    case "pairDirect":
      return JSON.parse(await pairDirect(req.params.hostName, req.params.announce ?? { mode: "broadcast" }));
    case "decodeQr": {
      const { width, height, luma } = req.params;
      return decodeQr(width, height, luma) ?? null;
    }
    case "findPairingPort": {
      const op = `port:${req.params.host}`;
      return findPairingPort(dialer(), req.params.host, req.params.hint, progress(op));
    }
    case "deviceConnect": {
      const s = await session(req.params.target);
      return JSON.parse(s.info);
    }
    case "deviceForget": {
      sessions.get(req.params.deviceId)?.session.free();
      sessions.delete(req.params.deviceId);
      return null;
    }
    case "deviceListApps":
      return withSession(req.params.target, async (s) => JSON.parse(await s.listApps()));
    case "deviceListProfiles":
      return withSession(req.params.target, async (s) => JSON.parse(await s.listProfiles()));
    case "deviceRemoveProfile":
      await withSession(req.params.target, (s) => s.removeProfile(req.params.uuid));
      return null;
    case "appleSignIn": {
      const { state, email, password, anisetteServer } = req.params;
      return JSON.parse(await appleSignIn(dialer(), state, email, password, anisetteServer, askUser));
    }
    case "appleTeams":
      return JSON.parse(await appleTeams(dialer(), req.params.state));
    case "appleSignOut":
      return appleSignOut(req.params.state);
    case "appleCertificates":
      return JSON.parse(await appleCertificates(dialer(), req.params.state, req.params.teamId));
    case "appleAppIds":
      return JSON.parse(await appleAppIds(dialer(), req.params.state, req.params.teamId));
    case "appleRevokeCertificate":
      return appleRevokeCertificate(dialer(), req.params.state, req.params.teamId, req.params.serial);
    case "answerPrompt":
      answer(req.params.promptId, req.params.answer);
      return null;
    case "encodeQr":
      return encodeQr(req.params.text) ?? null;
    case "rtcPort": {
      const pending = rtcRequests.get(req.params.requestId);
      rtcRequests.delete(req.params.requestId);
      if (pending) {
        if (req.params.port) pending.resolve(req.params.port);
        else pending.reject(codeError("rtc_failed", req.params.error ?? "no WebRTC connection to the relay"));
      }
      return null;
    }
    case "relayCaps": {
      const relay = currentWisp();
      if (!relay) return { sockets: false };
      return { sockets: await relay.hasSockets().catch(() => false) };
    }
    case "relayPeers": {
      const relay = currentWisp();
      if (!relay || !(await relay.hasInfo().catch(() => false))) return null;
      return relay.peers();
    }
    case "relayStatus": {
      const { link } = req.params;
      if (link) {
        const relay = wispDialerOver(async () => portTransport(await requestRtcPort(link)), "the relay (WebRTC)");
        try {
          return (await relay.hasInfo()) ? await relay.status() : null;
        } finally {
          relay.cancel();
        }
      }
      const relay = currentWisp();
      if (!relay || !(await relay.hasInfo().catch(() => false))) return null;
      return relay.status();
    }
    case "relayEndpoints": {
      const { link } = req.params;
      if (link) {
        const relay = wispDialerOver(async () => portTransport(await requestRtcPort(link)), "the relay (WebRTC)");
        try {
          return await endpointsOf(relay);
        } finally {
          relay.cancel();
        }
      }
      const relay = currentWisp();
      if (!relay) return { relay: false, relayIp: null, peerIp: null, relayPrefix: null };
      return endpointsOf(relay);
    }
    case "inspectIpa":
      return JSON.parse(inspectIpa(req.params.bytes));
    case "entitlementTable":
      return JSON.parse(entitlementTable(JSON.stringify(req.params)));
    case "entitlementView":
      return JSON.parse(entitlementView(JSON.stringify(req.params)));
    case "fetchBytes":
      return fetchBytes(dialer(), req.params.url, progress(req.params.op));
    case "davSend": {
      const p = req.params;
      const out = await davSend(dialer(), p.method, p.url, JSON.stringify(p.headers), p.body ?? new Uint8Array(), progress(p.op ?? ""));
      return JSON.parse(out);
    }
    case "davGet":
      return davGet(dialer(), req.params.url, JSON.stringify(req.params.headers), progress(req.params.op ?? ""));
    case "fetchText":
      return fetchText(dialer(), req.params.url);
    case "installApp": {
      const { target, ipa, request, op } = req.params;
      return withSession(target, async (s) =>
        JSON.parse(await s.installApp(dialer(), ipa, JSON.stringify(request), progress(op))),
      );
    }
    case "installAsIs": {
      const { target, ipa, name, op } = req.params;
      await withSession(target, (s) => s.install(ipa, name, progress(op)));
      return null;
    }
    case "refreshApp": {
      const { target, request, op } = req.params;
      return withSession(target, async (s) =>
        JSON.parse(await s.refreshApp(dialer(), JSON.stringify(request), progress(op))),
      );
    }
  }
}

self.onmessage = async (ev: MessageEvent<EngineRequest>) => {
  const req = ev.data;
  let res: EngineResponse;
  try {
    await ready;
    res = { type: "response", id: req.id, ok: true, result: await handle(req) };
  } catch (e) {
    const err = e as { message?: string; code?: string; step?: string; certificates?: string; appleState?: string };
    res = {
      type: "response",
      id: req.id,
      ok: false,
      error: {
        message: err?.message ?? String(e),
        code: err?.code,
        step: err?.step,
        certificates: err?.certificates,
        appleState: err?.appleState,
      },
    };
  }
  self.postMessage(res);
};
