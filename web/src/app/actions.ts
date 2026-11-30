// What the pages do: each user action as one async function over the app
// state and the engine. Pages stay thin: they show state and call these.

import { engine, EngineCallError } from "../engine-client";
import type {
  AppleTeam,
  DeviceInfo,
  DeviceTarget,
  InstallRequest,
  InstallResult,
  IpaInfo,
  PairResult,
  ProgressEvent,
  NetworkPeer,
} from "../engine-client/protocol";
import { t } from "../lib/i18n";
import { app, saveState } from "../state/app-state.svelte";
import type { AppRecord, DeviceRecord, IpaOrigin, StateV1 } from "../state/types";

export function state(): StateV1 {
  if (!app.state) throw new Error("state not loaded");
  return app.state;
}

const nowIso = () => new Date().toISOString();

function base64(bytes: Uint8Array): string {
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin);
}

function uuid(): string {
  return crypto.randomUUID ? crypto.randomUUID() : `${Date.now().toString(16)}-${Math.random().toString(16).slice(2)}`;
}

// ---------------------------------------------------------------- connection

/** Sends the connection settings to the worker (on load and on change). */
export async function applyConnection() {
  const s = state();
  await engine.call("configureConnection", { connection: plain(s.connection) });
  // Mode A with a saved login: rejoin the tailnet now, so device and Apple
  // calls work without a trip to Settings after every reload.
  if (s.connection.mode === "tailscale" && tailscaleLoggedIn() && !s.connection.tailscale.disconnected) {
    engine.call("tailscaleStart", {}).catch(() => {
      // Settings › Connection shows the state and the error.
    });
  }
}

/** Leaves the tailnet (the login is kept) and stays off until connectTailscale. */
export async function disconnectTailscale() {
  const s = state();
  s.connection.tailscale.disconnected = true;
  await saveState();
  // tailscale-web has no shutdown call: a fresh Worker is the way to stop it.
  engine.restart();
  await applyConnection();
}

/** Joins the tailnet (a login URL comes as an event when one is needed). */
export async function connectTailscale() {
  const s = state();
  if (s.connection.tailscale.disconnected) {
    s.connection.tailscale.disconnected = false;
    await saveState();
  }
  await applyConnection();
  return engine.call("tailscaleStart", {});
}

/** tailscale-web saved a node (a login) before. */
export function tailscaleLoggedIn(): boolean {
  return Object.keys(state().connection.tailscale.nodeState ?? {}).length > 0;
}

function plain<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

export function connectionReady(): boolean {
  const c = state().connection;
  if (c.mode === "dev") return !!c.devUrl;
  if (c.mode === "wisp") return !!c.wispUrl;
  return true;
}

// ---------------------------------------------------------------- devices

export function currentDevice(): DeviceRecord | null {
  const s = state();
  return s.devices.find((d) => d.id === s.currentDeviceId) ?? s.devices[0] ?? null;
}

export function target(d: DeviceRecord): DeviceTarget {
  return { deviceId: d.id, host: d.host, port: d.pairingPort || 49152, pairingFile: d.pairingFile };
}

/**
 * Saves a device made on the Devices page (pairing) and makes it current.
 * `host` is the address to use from now on (e.g. its tailnet 100.x); by
 * default the Wi-Fi address the helper saw during pairing.
 */
export async function addPairedDevice(r: PairResult, host = ""): Promise<DeviceRecord> {
  const s = state();
  const id = r.device.udid || r.identifier;
  const record: DeviceRecord = {
    id,
    name: r.device.name || "iPhone",
    model: r.device.model,
    udid: r.device.udid,
    host: host || r.deviceIp,
    pairingPort: 49152,
    pairingFile: r.pairingFile,
    hostAltIrk: r.hostAltIrk,
    hostUuid: uuid(),
    addedAt: nowIso(),
  };
  s.devices = [...s.devices.filter((d) => d.id !== id), record];
  s.currentDeviceId = id;
  await saveState();
  return record;
}

/** Imports a pairing file from another tool; the address comes later. */
export async function importPairingFile(bytes: Uint8Array, name: string, host: string): Promise<DeviceRecord> {
  const summary = await engine.call("inspectPairingFile", { bytes: bytes.slice() });
  if (!summary.usable) {
    if (summary.kind === "lockdown_only") throw new Error(t("import.kind.lockdown_only"));
    if (summary.kind === "pymobiledevice3") throw new Error(t("import.kind.pymobiledevice3"));
    throw new Error(t("import.kind.other", { kind: summary.error ? `${summary.kind}: ${summary.error}` : summary.kind }));
  }
  const s = state();
  const id = summary.udid || summary.identifier || uuid();
  const record: DeviceRecord = {
    id,
    name,
    model: "",
    udid: summary.udid ?? "",
    host,
    pairingPort: 49152,
    pairingFile: base64(bytes),
    hostUuid: uuid(),
    addedAt: nowIso(),
  };
  s.devices = [...s.devices.filter((d) => d.id !== id), record];
  s.currentDeviceId = id;
  await saveState();
  return record;
}

export async function removeDevice(id: string) {
  const s = state();
  await engine.call("deviceForget", { deviceId: id });
  s.devices = s.devices.filter((d) => d.id !== id);
  if (s.currentDeviceId === id) s.currentDeviceId = s.devices[0]?.id ?? null;
  await saveState();
}

/**
 * Opens (or reuses) the device's session. When the remembered port doesn't
 * answer, finds the pairing port again and remembers it.
 */
export async function connectDevice(d: DeviceRecord): Promise<DeviceInfo> {
  if (!d.host) throw new Error(t("devices.needHost"));
  try {
    const info = await engine.call("deviceConnect", { target: target(d) });
    await rememberInfo(d, info);
    return info;
  } catch (e) {
    const err = e as EngineCallError;
    if (err.step !== "dial_pairing" && err.step !== "handshake") throw e;
  }
  const port = await engine.call("findPairingPort", { host: d.host, hint: d.pairingPort });
  d.pairingPort = port;
  await saveState();
  const info = await engine.call("deviceConnect", { target: target(d) });
  await rememberInfo(d, info);
  return info;
}

// ---------------------------------------------------------------- tailnet

/** Hosts to offer as a device's address, and where they came from. */
export interface PeerList {
  /** "tailnet": tailscale-web's nodes. "relay": the Wisp relay's GET /api/peers. */
  source: "tailnet" | "relay";
  peers: NetworkPeer[];
  /** Tailscale: the exit node in use (its 100.x and machine name). */
  exitNodeIp?: string;
  exitNodeName?: string;
  /** Still joining the tailnet: the list comes later (watch onTailscale). */
  waiting?: boolean;
  /** Why the list is empty, for people. */
  note?: string;
}

/** The tailnet machine name ("iphone171", what the admin console shows), falling back to the node's own hostname. */
export function nodeLabel(n: { hostName: string; dnsName: string }): string {
  return n.dnsName.replace(/\.$/, "").split(".")[0] || n.hostName;
}

/**
 * Lists the hosts the current connection knows about. Only reads: it never
 * starts Tailscale or logs in (Settings and applyConnection do that), and
 * it never dials the hosts.
 */
export async function networkPeers(): Promise<PeerList | null> {
  const c = state().connection;
  if (c.mode === "tailscale") {
    const st = await engine.call("tailscaleStatus", {}).catch(() => null);
    if (st?.phase === "running") {
      const exit = st.exitNodes.find((n) => n.id === st.exitNodeId);
      return {
        source: "tailnet",
        peers: st.peers,
        exitNodeIp: exit?.tailscaleIP,
        exitNodeName: exit ? nodeLabel(exit) : undefined,
      };
    }
    if (st?.phase === "loading" || st?.phase === "starting") return { source: "tailnet", peers: [], waiting: true };
    return { source: "tailnet", peers: [], note: t("tailnet.notConnected") };
  }
  const url = c.mode === "wisp" ? c.wispUrl : c.devUrl;
  return url ? relayPeers(url) : null;
}

/** GET /api/peers next to the relay's /wisp/ (WISPProxy). Older relays have none: no list, no error. */
async function relayPeers(wispUrl: string): Promise<PeerList> {
  try {
    const api = new URL("../api/peers", wispUrl.replace(/^ws/i, "http"));
    const res = await fetch(api, { signal: AbortSignal.timeout(5000) });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const body = (await res.json()) as { source?: string; peers?: NetworkPeer[]; error?: string };
    const peers = (body.peers ?? []).filter((p) => typeof p?.ip === "string");
    return {
      source: "relay",
      peers: peers.map((p) => ({ ip: p.ip, name: p.name || p.ip, os: p.os ?? "", online: p.online ?? true })),
      note: body.error ? t("host.relayError", { error: body.error }) : peers.length ? undefined : t("host.relayEmpty"),
    };
  } catch {
    return { source: "relay", peers: [], note: t("host.relayNoList") };
  }
}

async function rememberInfo(d: DeviceRecord, info: DeviceInfo) {
  let changed = false;
  if (info.udid && d.udid !== info.udid) {
    d.udid = info.udid;
    changed = true;
  }
  if (info.productType && d.model !== info.productType) {
    d.model = info.productType;
    changed = true;
  }
  if (changed) await saveState();
}

// ---------------------------------------------------------------- Apple

export function appleState(): string {
  const s = state();
  return s.apple?.engineState ?? s.appleDraft ?? "";
}

/** Keeps the Apple state a failed engine call handed back, then rethrows. */
async function keepAppleState(e: unknown): Promise<never> {
  if (e instanceof EngineCallError && e.appleState) {
    const s = state();
    if (s.apple) s.apple.engineState = e.appleState;
    else s.appleDraft = e.appleState;
    await saveState();
  }
  throw e;
}

/**
 * Signs in (two-factor prompts go to the handler set with
 * `engine.setPromptHandler`). Picks the only team, or the first free one;
 * returns the teams so the page can offer a choice.
 */
export async function signIn(email: string, password: string): Promise<AppleTeam[]> {
  const s = state();
  const result = await engine
    .call("appleSignIn", {
      state: appleState(),
      email,
      password,
      anisetteServer: s.settings.anisette.remote.serverUrl,
    })
    .catch(keepAppleState);
  const team = result.teams.find((t) => t.free) ?? result.teams[0];
  if (!team) throw new Error("This Apple ID has no developer team.");
  const keepCert = s.apple && s.apple.email === email && s.apple.teamId === team.id ? s.apple.certificate : null;
  s.apple = {
    email,
    name: `${result.account.first_name} ${result.account.last_name}`.trim(),
    teamId: team.id,
    teamName: team.name,
    freeAccount: team.free,
    engineState: result.state,
    certificate: keepCert,
  };
  delete s.appleDraft;
  await saveState();
  return result.teams;
}

export async function chooseTeam(team: AppleTeam) {
  const a = state().apple;
  if (!a) return;
  if (a.teamId !== team.id) a.certificate = null;
  a.teamId = team.id;
  a.teamName = team.name;
  a.freeAccount = team.free;
  await saveState();
}

export async function signOut() {
  const s = state();
  if (!s.apple) return;
  try {
    s.apple.engineState = await engine.call("appleSignOut", { state: s.apple.engineState });
  } catch {
    // Forget locally either way.
  }
  s.apple = null;
  await saveState();
}

// ---------------------------------------------------------------- IPA bytes

/** Downloads an IPA: straight from the browser when CORS allows, else through the relay. */
export async function downloadIpa(url: string, onProgress: (e: ProgressEvent) => void): Promise<Uint8Array> {
  try {
    const resp = await fetch(url, { mode: "cors" });
    if (resp.ok && resp.body) {
      const total = Number(resp.headers.get("content-length")) || null;
      const reader = resp.body.getReader();
      const chunks: Uint8Array[] = [];
      let done = 0;
      for (;;) {
        const r = await reader.read();
        if (r.done) break;
        chunks.push(r.value);
        done += r.value.length;
        onProgress({ stage: "download", done, total });
      }
      const out = new Uint8Array(done);
      let at = 0;
      for (const c of chunks) {
        out.set(c, at);
        at += c.length;
      }
      return out;
    }
  } catch {
    // CORS or network: go through the engine and the relay.
  }
  const { op, done } = engine.operation(onProgress);
  try {
    return await engine.call("fetchBytes", { url, op });
  } finally {
    done();
  }
}

export async function inspectIpa(bytes: Uint8Array): Promise<IpaInfo> {
  return engine.call("inspectIpa", { bytes: bytes.slice() });
}

// ---------------------------------------------------------------- install

export interface InstallOptions {
  removeExtensions: boolean;
  displayName: string | null;
  increasedMemory: boolean;
  /** Set when Apple had no room for a certificate and the user picked one to revoke. */
  revokeSerial?: string | null;
}

/** Installs `ipa` on the current device and records it. */
export async function installIpa(
  ipa: Uint8Array,
  origin: IpaOrigin,
  options: InstallOptions,
  onProgress: (e: ProgressEvent) => void,
): Promise<AppRecord> {
  const s = state();
  const device = currentDevice();
  if (!device) throw new Error("No device: add one on the Devices page.");
  if (!s.apple) throw new Error("Not signed in: Settings › Apple ID.");
  await connectDevice(device);

  const info = await inspectIpa(ipa);
  const main = info.bundles.find((b) => b.kind === "app");
  const previous = s.apps.find((a) => a.deviceId === device.id && main && a.originalBundleId === main.bundle_id);
  const request: InstallRequest = {
    apple: s.apple.engineState,
    teamId: s.apple.teamId,
    deviceUdid: device.udid,
    deviceName: device.name,
    certificate: s.apple.certificate ? { p12: s.apple.certificate.p12, password: s.apple.certificate.p12Password } : null,
    revokeSerial: options.revokeSerial ?? null,
    previous: previous ? previousBundleIds(previous) : null,
    removeExtensions: options.removeExtensions,
    displayName: options.displayName,
    increasedMemory: options.increasedMemory,
  };
  const { op, done } = engine.operation(onProgress);
  let result: InstallResult;
  try {
    result = await engine
      .call("installApp", { target: target(device), ipa, request, op }, [ipa.buffer])
      .catch(keepAppleState);
  } finally {
    done();
  }
  return recordInstall(result, device, origin, options, previous);
}

/** The previous install's bundle path → identifier map, from the record. */
function previousBundleIds(a: AppRecord): Record<string, string> {
  const stored = (a as AppRecord & { bundleIds?: Record<string, string> }).bundleIds;
  return stored ?? {};
}

async function recordInstall(
  r: InstallResult,
  device: DeviceRecord,
  origin: IpaOrigin,
  options: InstallOptions,
  previous: AppRecord | undefined,
): Promise<AppRecord> {
  const s = state();
  const apple = s.apple!;
  apple.engineState = r.apple;
  apple.certificate = {
    serial: r.certificate.serial,
    expires: r.certificate.expires,
    machineName: r.certificate.machineName,
    p12: r.certificate.p12,
    p12Password: r.certificate.password,
  };
  const record: AppRecord & { bundleIds: Record<string, string> } = {
    bundleId: r.app.bundleId,
    originalBundleId: r.app.originalBundleId,
    name: r.app.name,
    version: r.app.version,
    deviceId: device.id,
    appIds: r.app.appIds.map((a) => ({ identifier: a.identifier, appIdId: a.appIdId, expires: a.expires })),
    removedExtensions: r.app.removedExtensions,
    expires: r.app.expires ?? new Date(Date.now() + 7 * 86400_000).toISOString(),
    certSerial: r.app.certSerial,
    origin,
    icon: r.app.icon ?? previous?.icon,
    installedAt: previous?.installedAt ?? nowIso(),
    refreshedAt: nowIso(),
    channel: previous?.channel,
    bundleIds: r.app.bundleIds,
  };
  if (options.displayName) record.name = options.displayName;
  s.apps = [...s.apps.filter((a) => !(a.deviceId === device.id && a.bundleId === record.bundleId)), record];
  await saveState();
  return record;
}

// ---------------------------------------------------------------- refresh

export type RefreshOutcome = "refreshed" | "reinstalled";

/**
 * Renews one app: new profiles only when its certificate and App IDs are
 * still there; otherwise downloads it again from where it came from and
 * reinstalls over itself (its data stays).
 */
export async function refreshApp(a: AppRecord, onProgress: (e: ProgressEvent) => void): Promise<RefreshOutcome> {
  const s = state();
  const device = s.devices.find((d) => d.id === a.deviceId);
  if (!device) throw new Error("That app's device was removed.");
  if (!s.apple) throw new Error("Not signed in: Settings › Apple ID.");
  await connectDevice(device);
  const { op, done } = engine.operation(onProgress);
  let r;
  try {
    r = await engine.call("refreshApp", {
      target: target(device),
      request: {
        apple: s.apple.engineState,
        teamId: s.apple.teamId,
        certSerial: a.certSerial,
        appIds: a.appIds.map((x) => ({ identifier: x.identifier })),
      },
      op,
    }).catch(keepAppleState);
  } finally {
    done();
  }
  s.apple.engineState = r.apple;
  if (!r.needsReinstall) {
    a.expires = r.expires ?? a.expires;
    a.refreshedAt = nowIso();
    await saveState();
    return "refreshed";
  }
  await saveState();
  if (a.origin.kind === "file") {
    throw new Error(`${a.name} needs a full reinstall (${r.needsReinstall}), and it came from a file: install it again from the Install page.`);
  }
  const url = a.origin.kind === "url" ? a.origin.url : a.origin.versionUrl;
  const ipa = await downloadIpa(url, onProgress);
  await installIpa(ipa, a.origin, { removeExtensions: a.removedExtensions.length > 0, displayName: null, increasedMemory: false }, onProgress);
  return "reinstalled";
}

/** Days left before `iso`, rounded down (negative once past). */
export function daysLeft(iso: string): number {
  return Math.floor((Date.parse(iso) - Date.now()) / 86400_000);
}

export function isEngineError(e: unknown, code: string): boolean {
  return e instanceof EngineCallError && e.code === code;
}
