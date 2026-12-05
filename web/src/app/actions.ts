// What the pages do: each user action as one async function over the app
// state and the engine. Pages stay thin: they show state and call these.

import { engine, EngineCallError } from "../engine-client";
import type {
  AppleTeam,
  DeviceInfo,
  DeviceTarget,
  Endpoints,
  EntitlementChoices,
  EntitlementRow,
  EntitlementTableRequest,
  InstallRequest,
  InstallResult,
  IpaInfo,
  PairResult,
  ProgressEvent,
  NetworkPeer,
  SeenEntitlement,
} from "../engine-client/protocol";
import { thisDeviceHost, type HostVia } from "../lib/device-host";
import { t } from "../lib/i18n";
import { seenAppIds } from "../lib/entitlement-plan";
import {
  fileUrl,
  ipaEntries,
  parseMultistatus,
  storageBase,
  storageHeaders,
  storedName,
  type DavEntry,
  type StorageSetting,
} from "../lib/ipa-storage";
import { asIsCheck } from "../lib/own-build";
import { app, saveState } from "../state/app-state.svelte";
import { adoptedRecord, findSignedApps, liveSerials, type FoundApp } from "../state/adopt";
import { KEEPING_IPAS, keepIpa, keptIpa, pruneIpas } from "../state/ipa-store";
import type { AppleRecord, AppRecord, DeviceRecord, IpaOrigin, StateV1 } from "../state/types";
import { sameAppleId } from "../state/store";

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
  connectionEnds = null;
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
  if (c.mode === "wisp") return !!c.wispUrl;
  return true;
}

// ---------------------------------------------------------------- devices

export function currentDevice(): DeviceRecord | null {
  const s = state();
  return s.devices.find((d) => d.id === s.currentDeviceId) ?? s.devices[0] ?? null;
}

/** What the page's relay says about the connection, for devices the page runs on; asked once per connection. */
let connectionEnds: Endpoints | null = null;

async function knowConnection(): Promise<void> {
  if (connectionEnds) return;
  connectionEnds = await engine.call("relayEndpoints", {}).catch(() => null);
}

/** The device's address now: the one on record, or for the device the page runs on, the one its connection reaches it at. */
export function deviceHost(d: DeviceRecord): { host: string; via: HostVia } {
  return d.thisDevice ? thisDeviceHost(connectionEnds, d.host) : { host: d.host, via: "stored" };
}

export function target(d: DeviceRecord): DeviceTarget {
  return { deviceId: d.id, host: deviceHost(d).host, port: d.pairingPort || 49152, pairingFile: d.pairingFile };
}

/**
 * Saves a device made on the Devices page (pairing) and makes it current.
 * `host` is the address to use from now on (e.g. its tailnet 100.x); by
 * default the Wi-Fi address the relay saw during pairing.
 */
export async function addPairedDevice(r: PairResult, host = "", thisDevice = false): Promise<DeviceRecord> {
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
    ...(thisDevice ? { thisDevice: true } : {}),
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
  if (d.thisDevice) await knowConnection();
  const { host, via } = deviceHost(d);
  if (!host) throw new Error(t("devices.needHost"));
  try {
    try {
      const info = await engine.call("deviceConnect", { target: target(d) });
      await rememberInfo(d, info);
      return info;
    } catch (e) {
      const err = e as EngineCallError;
      if (err.step !== "dial_pairing" && err.step !== "handshake") throw e;
    }
    const port = await engine.call("findPairingPort", { host, hint: d.pairingPort });
    d.pairingPort = port;
    await saveState();
    const info = await engine.call("deviceConnect", { target: target(d) });
    await rememberInfo(d, info);
    return info;
  } catch (e) {
    // Through LocalDevVPN: nothing answers at 10.7.0.1 while it is off.
    const code = (e as EngineCallError).code;
    if (via === "localdevvpn" && (code === "refused" || code === "timeout" || code === "unreachable" || code === "no_answer" || code === "not_found")) {
      throw new Error(t("devices.localDevVpn", { message: e instanceof Error ? e.message : String(e) }));
    }
    throw e;
  }
}

// ---------------------------------------------------------------- tailnet

/** Hosts to offer as a device's address, and where they came from. */
export interface PeerList {
  /** "tailnet": tailscale-web's nodes. "relay": the Wisp relay's PEERS. */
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
  return c.wispUrl ? relayPeers() : null;
}

/**
 * The relay's PEERS, over the Wisp connection itself (WebSocket or WebRTC
 * alike). A relay without the information extension: no list, no error.
 */
async function relayPeers(): Promise<PeerList> {
  try {
    const body = await engine.call("relayPeers", {});
    if (!body) return { source: "relay", peers: [], note: t("host.relayNoList") };
    const peers = body.peers.filter((p) => typeof p?.ip === "string");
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

/** The Apple ID with this email, if it's signed in here. */
export function appleAccount(email: string): AppleRecord | null {
  return state().appleAccounts.find((a) => sameAppleId(a.email, email)) ?? null;
}

/** The Apple ID that signs installs to `device`: its own choice, else the default one. */
export function appleForDevice(device: DeviceRecord | null): AppleRecord | null {
  return (device?.appleId ? appleAccount(device.appleId) : null) ?? currentApple();
}

/** Picks the Apple ID for one device ("" = the default one). */
export async function setDeviceApple(device: DeviceRecord, email: string) {
  if (email) device.appleId = email;
  else delete device.appleId;
  await saveState();
}

/** The default Apple ID (Devices › Apple ID), for devices without their own; null when there's none. */
export function currentApple(): AppleRecord | null {
  const s = state();
  return (s.currentAppleId ? appleAccount(s.currentAppleId) : null) ?? s.appleAccounts[0] ?? null;
}

/**
 * The siw-apple state a sign-in starts from: that account's own, else the
 * unfinished sign-in's, else the current account's. Its anisette identity
 * carries over, so this page is one machine with several Apple IDs, as a Mac
 * would be.
 */
export function appleState(email?: string): string {
  const s = state();
  return (email ? appleAccount(email)?.engineState : undefined) ?? s.appleDraft ?? currentApple()?.engineState ?? "";
}

/** Keeps the Apple state a failed engine call handed back (for `email`'s account), then rethrows. */
async function keepAppleState(e: unknown, email?: string): Promise<never> {
  if (e instanceof EngineCallError && e.appleState) {
    const account = email ? appleAccount(email) : null;
    if (account) account.engineState = e.appleState;
    else state().appleDraft = e.appleState;
    await saveState();
  }
  throw e;
}

/**
 * Signs in an Apple ID, new or again (two-factor prompts go to the handler
 * set with `engine.setPromptHandler`), and makes it the current one. Picks
 * the only team, or the first free one; returns the teams so the page can
 * offer a choice.
 */
export async function signIn(email: string, password: string): Promise<AppleTeam[]> {
  const s = state();
  const result = await engine
    .call("appleSignIn", {
      state: appleState(email),
      email,
      password,
      anisetteServer: s.settings.anisette.remote.serverUrl,
    })
    .catch((e) => keepAppleState(e, email));
  const team = result.teams.find((t) => t.free) ?? result.teams[0];
  if (!team) throw new Error("This Apple ID has no developer team.");
  const existing = appleAccount(email);
  const record: AppleRecord = {
    email,
    name: `${result.account.first_name} ${result.account.last_name}`.trim(),
    teamId: team.id,
    teamName: team.name,
    freeAccount: team.free,
    engineState: result.state,
    certificate: existing && existing.teamId === team.id ? existing.certificate : null,
  };
  s.appleAccounts = existing ? s.appleAccounts.map((a) => (a === existing ? record : a)) : [...s.appleAccounts, record];
  s.currentAppleId = record.email;
  delete s.appleDraft;
  await saveState();
  return result.teams;
}

/** Picks which Apple ID new installs use. */
export async function useAppleId(email: string) {
  const a = appleAccount(email);
  if (!a) return;
  state().currentAppleId = a.email;
  await saveState();
}

export async function chooseTeam(email: string, team: AppleTeam) {
  const a = appleAccount(email);
  if (!a) return;
  if (a.teamId !== team.id) a.certificate = null;
  a.teamId = team.id;
  a.teamName = team.name;
  a.freeAccount = team.free;
  await saveState();
}

/** Signs an Apple ID out and forgets it here. Apps it signed stay; refreshing them needs it again. */
export async function signOut(email: string) {
  const s = state();
  const a = appleAccount(email);
  if (!a) return;
  try {
    await engine.call("appleSignOut", { state: a.engineState });
  } catch {
    // Forget locally either way.
  }
  s.appleAccounts = s.appleAccounts.filter((x) => x !== a);
  if (s.currentAppleId && sameAppleId(s.currentAppleId, email)) s.currentAppleId = s.appleAccounts[0]?.email ?? null;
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

/** Each App ID's entitlement list (lib/entitlement-plan.ts gives the App IDs), by id. */
export async function entitlementTable(req: EntitlementTableRequest): Promise<Record<string, EntitlementRow[]>> {
  const out = await engine.call("entitlementTable", req);
  return Object.fromEntries(out.map((x) => [x.id, x.rows]));
}

/**
 * The record of an earlier install of this IPA on `device` that installing
 * it again replaces (and whose identifiers it keeps): with its own
 * identifiers, the one of that identifier; else the renamed one.
 */
export function previousInstall(device: DeviceRecord, info: IpaInfo, keepIds: boolean): AppRecord | undefined {
  const main = info.bundles.find((b) => b.kind === "app");
  if (!main) return undefined;
  return state().apps.find(
    (a) =>
      a.deviceId === device.id &&
      (keepIds ? a.bundleId === main.bundle_id : a.originalBundleId === main.bundle_id && !a.keepsBundleIds && !a.asIs),
  );
}

// ---------------------------------------------------------------- install

export interface InstallOptions {
  removeExtensions: boolean;
  /** Keep the extensions but give them no App IDs: they use the main app's profile. */
  shareMainProfile?: boolean;
  /** Keep the IPA's own identifiers (lib/own-build.ts). */
  keepBundleIds?: boolean;
  displayName: string | null;
  /** Entitlement choices by App ID bundle path (lib/entitlement-plan.ts). */
  entitlements?: Record<string, EntitlementChoices>;
  /** Set when Apple had no room for a certificate and the user picked one to revoke. */
  revokeSerial?: string | null;
  /** The picked file (a file install): kept in this browser for reinstalls (state/ipa-store.ts). */
  keepFile?: Blob;
  /** Reinstalling from the IPA kept for it: the record keeps pointing at it. */
  keptIpa?: AppRecord["keptIpa"];
  /** Installing an IPA from the IPA storage: the record points at it (no upload). */
  storedIpa?: AppRecord["storedIpa"];
  /** keepFile couldn't be saved to the IPA storage (the install itself went on). */
  onStoreError?: (e: unknown) => void;
}

/** Installs `ipa` on the current device, signed with its Apple ID (or `account`), and records it. */
export async function installIpa(
  ipa: Uint8Array,
  origin: IpaOrigin,
  options: InstallOptions,
  onProgress: (e: ProgressEvent) => void,
  account?: AppleRecord,
): Promise<AppRecord> {
  const s = state();
  const device = currentDevice();
  if (!device) throw new Error("No device: add one on the Devices page.");
  const apple = account ?? appleForDevice(device);
  if (!apple) throw new Error("No Apple ID: add one on the Devices page.");
  await connectDevice(device);

  const info = await inspectIpa(ipa);
  const keepIds = !!options.keepBundleIds;
  const previous = previousInstall(device, info, keepIds);
  const request: InstallRequest = {
    apple: apple.engineState,
    teamId: apple.teamId,
    deviceUdid: device.udid,
    deviceName: device.name,
    certificate: apple.certificate ? { p12: apple.certificate.p12, password: apple.certificate.p12Password } : null,
    revokeSerial: options.revokeSerial ?? null,
    previous: previous && !keepIds ? previousBundleIds(previous) : null,
    removeExtensions: options.removeExtensions,
    shareMainProfile: !options.removeExtensions && !!options.shareMainProfile,
    keepBundleIds: keepIds,
    displayName: options.displayName,
    entitlements: options.entitlements && plain(options.entitlements),
    freeAccount: apple.freeAccount,
  };
  // The picked file goes into this browser while it installs.
  const keepFile = KEEPING_IPAS && origin.kind === "file" ? options.keepFile : undefined;
  const keepId = uuid();
  const keeping = keepFile ? keepIpa(keepId, keepFile, origin.kind === "file" ? origin.fileName : "") : null;
  const { op, done } = engine.operation(onProgress);
  let result: InstallResult;
  try {
    result = await engine
      .call("installApp", { target: target(device), ipa, request, op }, [ipa.buffer])
      .catch((e) => keepAppleState(e, apple.email));
  } catch (e) {
    if (keeping) void keeping.then(pruneKeptIpas);
    throw e;
  } finally {
    done();
    // It may have registered App IDs.
    appIdLists.clear();
  }
  let kept: AppRecord["keptIpa"];
  if (keepFile && keeping && (await keeping)) kept = { id: keepId, size: keepFile.size };
  else if (origin.kind === "file" && options.keptIpa) kept = plain(options.keptIpa);
  // A picked file goes to the IPA storage, when there is one.
  let stored = origin.kind === "file" && options.storedIpa ? plain(options.storedIpa) : undefined;
  if (origin.kind === "file" && options.keepFile && !stored && storageOn()) {
    try {
      stored = await storeIpa(new Uint8Array(await options.keepFile.arrayBuffer()), origin.fileName, onProgress);
    } catch (e) {
      options.onStoreError?.(e);
    }
  }
  return recordInstall(result, device, origin, options, previous, apple, info, kept, stored);
}

// ---------------------------------------------------------------- IPA storage

/** Where IPAs are kept (lib/ipa-storage.ts); off unless set. */
export function storageSetting(): StorageSetting {
  return app.state?.storage ?? { kind: "off" };
}

/** Whether the IPA storage is set up. */
export function storageOn(): boolean {
  return storageBase(storageSetting()) !== null;
}

function storageRoot(): string {
  const base = storageBase(storageSetting());
  if (!base) throw new Error(t("storage.off"));
  return base;
}

function storageError(status: number, text: string): Error {
  const why = status === 401 || status === 403 ? t("storage.denied") : `HTTP ${status}`;
  return Object.assign(new Error(t("storage.failed", { why })), { detail: text.slice(0, 200) });
}

/** The IPAs in the storage folder, newest first. */
export async function listStoredIpas(): Promise<DavEntry[]> {
  const r = await engine.call("davSend", {
    method: "PROPFIND",
    url: storageRoot(),
    headers: [...storageHeaders(storageSetting()), ["Depth", "1"], ["Content-Type", "application/xml"]],
  });
  if (r.status === 404) return [];
  if (r.status !== 207) throw storageError(r.status, r.text);
  return ipaEntries(parseMultistatus(r.text)).sort((a, b) => Date.parse(b.modified ?? "") - Date.parse(a.modified ?? "") || a.name.localeCompare(b.name));
}

/**
 * Keeps `ipa` (picked as `fileName`) in the storage folder: under that
 * name, or with " (2)"… when another file has it; a file of the same name
 * and size already there is taken as it is.
 */
export async function storeIpa(ipa: Uint8Array, fileName: string, onProgress: (e: ProgressEvent) => void): Promise<{ name: string; size: number }> {
  const root = storageRoot();
  const { name, reuse } = storedName(fileName, ipa.length, await listStoredIpas());
  if (reuse) return { name, size: ipa.length };
  const { op, done } = engine.operation(onProgress);
  try {
    const body = ipa.slice();
    const r = await engine.call(
      "davSend",
      { method: "PUT", url: fileUrl(root, name), headers: [...storageHeaders(storageSetting()), ["Content-Type", "application/octet-stream"]], body, op },
      [body.buffer],
    );
    if (r.status !== 200 && r.status !== 201 && r.status !== 204) throw storageError(r.status, r.text);
  } finally {
    done();
  }
  return { name, size: ipa.length };
}

/** An IPA from the storage folder. */
export async function readStoredIpa(name: string, onProgress: (e: ProgressEvent) => void): Promise<Uint8Array> {
  const root = storageRoot();
  const { op, done } = engine.operation(onProgress);
  try {
    return await engine.call("davGet", { url: fileUrl(root, name), headers: storageHeaders(storageSetting()), op });
  } finally {
    done();
  }
}

/** Deletes an IPA from the storage folder (records pointing at it then ask for the file again). */
export async function deleteStoredIpa(name: string): Promise<void> {
  const r = await engine.call("davSend", { method: "DELETE", url: fileUrl(storageRoot(), name), headers: storageHeaders(storageSetting()) });
  if (r.status !== 200 && r.status !== 204 && r.status !== 404) throw storageError(r.status, r.text);
  for (const a of state().apps) {
    if (a.storedIpa?.name === name) a.storedIpa = undefined;
  }
  await saveState();
}

/** Deletes the kept IPAs no app record points at. */
export async function pruneKeptIpas(): Promise<void> {
  const ids = (app.state?.apps ?? []).map((a) => a.keptIpa?.id).filter((x): x is string => !!x);
  await pruneIpas(new Set(ids));
}

/**
 * The IPA kept for `a`: in the IPA storage, else in this browser; null
 * when there's none (or it's gone: then the record stops pointing at it).
 */
async function keptBytes(a: AppRecord, onProgress: (e: ProgressEvent) => void = () => {}): Promise<Uint8Array | null> {
  if (a.origin.kind !== "file") return null;
  if (a.storedIpa && storageOn()) {
    try {
      return await readStoredIpa(a.storedIpa.name, onProgress);
    } catch (e) {
      if (!(e instanceof EngineCallError && e.code === "http_status" && /\b404\b/.test(e.message))) throw e;
      a.storedIpa = undefined;
      await saveState();
    }
  }
  if (!a.keptIpa) return null;
  const k = await keptIpa(a.keptIpa.id);
  if (!k) {
    a.keptIpa = undefined;
    await saveState();
    return null;
  }
  return new Uint8Array(await k.file.arrayBuffer());
}

/** Whether a reinstall of `a` has its IPA without asking for the file. */
export function hasKeptIpa(a: AppRecord): boolean {
  return a.origin.kind !== "file" || !!a.keptIpa || (!!a.storedIpa && storageOn());
}

/** Takes `a` off the list (the app stays on the iPhone) with its kept IPA. */
export async function forgetApp(a: AppRecord): Promise<void> {
  const s = state();
  s.apps = s.apps.filter((x) => x !== a);
  await saveState();
  await pruneKeptIpas();
}

/** The team's App ID identifiers, per Apple ID and team, for a few minutes. */
const appIdLists = new Map<string, { at: number; ids: Promise<ReadonlySet<string>> }>();
const APP_ID_LIST_MS = 5 * 60_000;

/** The identifiers of the App IDs on `apple`'s team (whether an IPA's own identifiers are the team's). */
export function teamAppIds(apple: AppleRecord): Promise<ReadonlySet<string>> {
  const key = `${apple.email}\n${apple.teamId}`;
  const hit = appIdLists.get(key);
  if (hit && Date.now() - hit.at < APP_ID_LIST_MS) return hit.ids;
  const ids = engine
    .call("appleAppIds", { state: apple.engineState, teamId: apple.teamId })
    .then(async (r) => {
      apple.engineState = r.state;
      await saveState();
      return new Set(r.appIds) as ReadonlySet<string>;
    })
    .catch((e) => {
      appIdLists.delete(key);
      return keepAppleState(e, apple.email);
    });
  appIdLists.set(key, { at: Date.now(), ids });
  return ids;
}

/**
 * Installs `ipa` on the current device as it is, with its developer's
 * signature: its own profiles must already let it on this iPhone
 * (lib/own-build.ts). No Apple ID; the record can't be refreshed.
 */
export async function installAsIs(
  ipa: Uint8Array,
  origin: IpaOrigin,
  info: IpaInfo,
  onProgress: (e: ProgressEvent) => void,
): Promise<AppRecord> {
  const s = state();
  const device = currentDevice();
  if (!device) throw new Error("No device: add one on the Devices page.");
  const main = info.bundles[0];
  const check = asIsCheck(info, device.udid);
  if (!main || !check?.ok) throw new Error(`${info.name} can't be installed as it is on ${device.name}: its profile doesn't allow it.`);
  await connectDevice(device);
  const { op, done } = engine.operation(onProgress);
  try {
    await engine.call("installAsIs", { target: target(device), ipa, name: main.bundle_id, op }, [ipa.buffer]);
  } finally {
    done();
  }
  const previous = s.apps.find((a) => a.deviceId === device.id && a.bundleId === main.bundle_id);
  const record: AppRecord = {
    bundleId: main.bundle_id,
    originalBundleId: main.bundle_id,
    name: info.name,
    version: info.short_version,
    deviceId: device.id,
    appIds: [],
    removedExtensions: [],
    asIs: true,
    expires: check.expires ?? new Date(Date.now() + 365 * 86400_000).toISOString(),
    certSerial: "",
    origin,
    icon: info.icon ?? previous?.icon,
    installedAt: previous?.installedAt ?? nowIso(),
    refreshedAt: nowIso(),
    channel: previous?.channel,
  };
  s.apps = [...s.apps.filter((a) => !(a.deviceId === device.id && a.bundleId === record.bundleId)), record];
  await saveState();
  return record;
}

/** The previous install's bundle path → identifier map, from the record. */
function previousBundleIds(a: AppRecord): Record<string, string> {
  return a.bundleIds ?? {};
}

async function recordInstall(
  r: InstallResult,
  device: DeviceRecord,
  origin: IpaOrigin,
  options: InstallOptions,
  previous: AppRecord | undefined,
  apple: AppleRecord,
  info: IpaInfo,
  keptIpa: AppRecord["keptIpa"],
  storedIpa: AppRecord["storedIpa"],
): Promise<AppRecord> {
  const s = state();
  const kept = info.bundles
    .filter((b) => b.kind !== "other" && !r.app.removedExtensions.includes(b.path))
    .sort((a, b) => a.path.split("/").length - b.path.split("/").length);
  apple.engineState = r.apple;
  apple.certificate = {
    serial: r.certificate.serial,
    expires: r.certificate.expires,
    machineName: r.certificate.machineName,
    p12: r.certificate.p12,
    p12Password: r.certificate.password,
  };
  const record: AppRecord = {
    bundleId: r.app.bundleId,
    originalBundleId: r.app.originalBundleId,
    name: r.app.name,
    version: r.app.version,
    deviceId: device.id,
    appIds: r.app.appIds.map((a) => ({ identifier: a.identifier, appIdId: a.appIdId, expires: a.expires })),
    removedExtensions: r.app.removedExtensions,
    sharesMainProfile: r.app.sharesMainProfile || undefined,
    keepsBundleIds: r.app.keepsBundleIds || undefined,
    capabilities: r.app.capabilities?.map((c) => ({ name: c.name, outcome: c.outcome, detail: c.detail })),
    expires: r.app.expires ?? new Date(Date.now() + 7 * 86400_000).toISOString(),
    certSerial: r.app.certSerial,
    origin,
    keptIpa,
    storedIpa,
    icon: r.app.icon ?? previous?.icon,
    installedAt: previous?.installedAt ?? nowIso(),
    refreshedAt: nowIso(),
    channel: previous?.channel,
    appleId: apple.email,
    bundleIds: r.app.bundleIds,
    bundleEntitlements: kept.map((b, i) => ({ path: b.path, name: i === 0 ? info.name : b.executable, xml: b.entitlements })),
    entitlementChoices: options.entitlements && plain(options.entitlements),
  };
  if (options.displayName) record.name = options.displayName;
  s.apps = [...s.apps.filter((a) => !(a.deviceId === device.id && a.bundleId === record.bundleId)), record];
  await saveState();
  await pruneKeptIpas();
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
  if (a.asIs) throw new Error(t("apps.asIsNoRefresh", { name: a.name }));
  const s = state();
  const device = s.devices.find((d) => d.id === a.deviceId);
  if (!device) throw new Error("That app's device was removed.");
  // The Apple ID that signed it (older records: the device's).
  const apple = a.appleId ? appleAccount(a.appleId) : appleForDevice(device);
  if (!apple) {
    throw new Error(
      a.appleId
        ? `${a.name} was signed with ${a.appleId}, which isn't signed in here: add it on the Devices page.`
        : "No Apple ID: add one on the Devices page.",
    );
  }
  await connectDevice(device);
  const { op, done } = engine.operation(onProgress);
  let r;
  try {
    r = await engine.call("refreshApp", {
      target: target(device),
      request: {
        apple: apple.engineState,
        teamId: apple.teamId,
        certSerial: a.certSerial,
        // A copy: the record's array is a state proxy, which postMessage can't clone.
        certSerials: a.certSerials && plain(a.certSerials),
        appIds: a.appIds.map((x) => ({ identifier: x.identifier })),
      },
      op,
    }).catch((e) => keepAppleState(e, apple.email));
  } finally {
    done();
  }
  apple.engineState = r.apple;
  a.appleId ??= apple.email;
  if (!r.needsReinstall) {
    a.expires = r.expires ?? a.expires;
    a.refreshedAt = nowIso();
    await saveState();
    return "refreshed";
  }
  await saveState();
  if (a.origin.kind === "device") {
    throw new Error(
      t(r.needsReinstall === "certificate" ? "apps.foundCertGone" : "apps.foundAppIdGone", { name: a.name }),
    );
  }
  let ipa: Uint8Array;
  if (a.origin.kind === "file") {
    const kept = await keptBytes(a, onProgress);
    if (!kept) {
      throw new Error(`${a.name} needs a full reinstall (${r.needsReinstall}), and it came from a file: install it again from the Install page.`);
    }
    ipa = kept;
  } else {
    ipa = await downloadIpa(a.origin.kind === "url" ? a.origin.url : a.origin.versionUrl, onProgress);
  }
  await installIpa(
    ipa,
    a.origin,
    {
      removeExtensions: a.removedExtensions.length > 0,
      shareMainProfile: a.sharesMainProfile,
      keepBundleIds: a.keepsBundleIds,
      displayName: null,
      entitlements: a.entitlementChoices,
      keptIpa: a.keptIpa,
      storedIpa: a.storedIpa,
    },
    onProgress,
    apple,
  );
  return "reinstalled";
}

/**
 * Installs an app again with new entitlement choices: the signature holds
 * its entitlements, so they only change with a new one. Downloads it from
 * where it came from, takes the IPA kept in this browser, or `file` (the
 * IPA picked again); the rest of its last install's settings stay.
 */
export async function reinstallApp(
  a: AppRecord,
  entitlements: Record<string, EntitlementChoices> | undefined,
  onProgress: (e: ProgressEvent) => void,
  file?: File,
  onStoreError?: (e: unknown) => void,
): Promise<AppRecord> {
  const apple = a.appleId ? appleAccount(a.appleId) : appleForDevice(currentDevice());
  if (!apple) throw new Error(t("apps.noAppleFor", { name: a.name, email: a.appleId ?? "?" }));
  let ipa: Uint8Array;
  let origin = a.origin;
  let keptIpa: AppRecord["keptIpa"];
  let storedIpa: AppRecord["storedIpa"];
  if (file) {
    ipa = new Uint8Array(await file.arrayBuffer());
    origin = { kind: "file", fileName: file.name };
  } else if (a.origin.kind === "url" || a.origin.kind === "source") {
    ipa = await downloadIpa(a.origin.kind === "url" ? a.origin.url : a.origin.versionUrl, onProgress);
  } else {
    keptIpa = a.keptIpa && plain(a.keptIpa);
    storedIpa = a.storedIpa && plain(a.storedIpa);
    const kept = await keptBytes(a, onProgress);
    if (!kept) throw new Error(t("apps.entNeedsFile", { name: a.name }));
    if (!a.storedIpa) storedIpa = undefined;
    ipa = kept;
  }
  const info = await inspectIpa(ipa);
  const main = info.bundles.find((b) => b.kind === "app");
  if (main?.bundle_id !== a.originalBundleId) {
    throw new Error(t("apps.entOtherIpa", { name: a.name, id: main?.bundle_id ?? "?", want: a.originalBundleId }));
  }
  return installIpa(
    ipa,
    origin,
    {
      removeExtensions: a.removedExtensions.length > 0,
      shareMainProfile: a.sharesMainProfile,
      keepBundleIds: a.keepsBundleIds,
      displayName: null,
      entitlements,
      keepFile: file,
      keptIpa,
      storedIpa,
      onStoreError,
    },
    onProgress,
    apple,
  );
}

/** One App ID of an installed app as the iPhone shows it (InstalledEntitlements.svelte). */
export interface SeenAppId {
  identifier: string;
  main: boolean;
  /** There's a profile for it on the iPhone. */
  profile: boolean;
  /** The iPhone listed its signature's entitlements. */
  signed: boolean;
  rows: SeenEntitlement[];
}

/**
 * What an installed app's App IDs allow (their profiles on the iPhone) and
 * what it has (its signature, as the iPhone lists it): for apps without
 * their IPA's entitlements, to see, not to change. Null: it isn't on the
 * iPhone.
 */
export async function installedEntitlements(a: AppRecord): Promise<SeenAppId[] | null> {
  const device = state().devices.find((d) => d.id === a.deviceId);
  if (!device) throw new Error("That app's device was removed.");
  await connectDevice(device);
  const apps = await engine.call("deviceListApps", { target: target(device) });
  const profiles = await engine.call("deviceListProfiles", { target: target(device) });
  const ids = seenAppIds(a, apps, profiles);
  if (!ids) return null;
  const out = await engine.call(
    "entitlementView",
    ids.map((i) => ({ id: i.identifier, profile: i.profile, signed: i.signed })),
  );
  const rows = new Map(out.map((x) => [x.id, x.rows]));
  return ids.map((i) => ({
    identifier: i.identifier,
    main: i.main,
    profile: i.profile !== null,
    signed: i.signed !== null,
    rows: rows.get(i.identifier) ?? [],
  }));
}

// ---------------------------------------------------------------- apps found on the iPhone

/** An app another sideloader installed, and whether Sideinstall can refresh it. */
export interface FoundOnDevice extends FoundApp {
  /** Its certificates still on the team: none = revoked; null = couldn't ask Apple. */
  live: string[] | null;
}

export interface DeviceScan {
  /** Apps signed by the team of an Apple ID here that Sideinstall doesn't know yet. */
  found: FoundOnDevice[];
  /** Teams not signed in here that signed apps on it: sign in with one to take them over. */
  otherTeams: { teamId: string; teamName: string; apps: string[] }[];
}

/**
 * Looks for apps on `device` that another sideloader (SideStore, AltStore,
 * Xcode…) signed with one of this page's Apple IDs: their profiles say the
 * team, App IDs and certificates. Asks Apple which of those certificates are
 * still on the team.
 */
export async function scanDevice(device: DeviceRecord): Promise<DeviceScan> {
  const s = state();
  await connectDevice(device);
  const apps = await engine.call("deviceListApps", { target: target(device) });
  const profiles = await engine.call("deviceListProfiles", { target: target(device) });
  const known = new Set(s.apps.filter((a) => a.deviceId === device.id).map((a) => a.bundleId));
  const all = findSignedApps(apps, profiles, s.appleAccounts).filter((f) => !known.has(f.bundleId));
  const onTeam = new Map<string, string[] | null>();
  for (const f of all) {
    if (!f.appleId || onTeam.has(f.appleId)) continue;
    const apple = appleAccount(f.appleId);
    if (!apple) continue;
    try {
      const r = await engine.call("appleCertificates", { state: apple.engineState, teamId: apple.teamId });
      apple.engineState = r.state;
      onTeam.set(f.appleId, r.certificates.map((c) => c.serial));
    } catch (e) {
      if (e instanceof EngineCallError && e.appleState) apple.engineState = e.appleState;
      onTeam.set(f.appleId, null);
    }
  }
  await saveState();
  const found = all
    .filter((f) => f.appleId)
    .map((f) => {
      const serials = onTeam.get(f.appleId!) ?? null;
      return { ...f, live: serials ? liveSerials(f, serials) : null };
    });
  const others = new Map<string, { teamId: string; teamName: string; apps: string[] }>();
  for (const f of all.filter((x) => !x.appleId)) {
    const team = others.get(f.teamId) ?? { teamId: f.teamId, teamName: f.teamName, apps: [] };
    team.apps.push(f.name);
    others.set(f.teamId, team);
  }
  return { found, otherTeams: [...others.values()] };
}

/** Records the apps picked from a scan, so the Apps page refreshes them. */
export async function adoptApps(device: DeviceRecord, picked: FoundOnDevice[]): Promise<AppRecord[]> {
  const s = state();
  const now = nowIso();
  const records = picked
    .filter((f) => f.appleId && f.live?.length !== 0)
    .map((f) => adoptedRecord(f, device.id, f.appleId!, f.live, now));
  const ids = new Set(records.map((r) => r.bundleId));
  s.apps = [...s.apps.filter((a) => !(a.deviceId === device.id && ids.has(a.bundleId))), ...records];
  await saveState();
  return records;
}

/** Days left before `iso`, rounded down (negative once past). */
export function daysLeft(iso: string): number {
  return Math.floor((Date.parse(iso) - Date.now()) / 86400_000);
}

export function isEngineError(e: unknown, code: string): boolean {
  return e instanceof EngineCallError && e.code === code;
}
