/// <reference lib="webworker" />
// engine Worker: hosts the Rust core (siw-engine), the dialers (Wisp,
// tailscale-web, dev bridge) and one cached session per iPhone.

import init, {
  DeviceSession,
  appleCertificates,
  appleRevokeCertificate,
  appleSignIn,
  appleSignOut,
  appleTeams,
  fetchBytes,
  fetchText,
  findPairingPort,
  probePairingPorts,
  generateTestPairingFile,
  initLogging,
  inspectIpa,
  inspectPairingFile,
  openDeviceSession,
  pairViaHelper,
  s1Connect,
  version,
  type JsDialer,
} from "../engine-pkg/siw_engine";
import { bridgeDialer } from "./bridge-dialer";
import { wispDialer } from "./wisp-dialer";
import * as tailscale from "./tailscale-dialer";
import type {
  DeviceTarget,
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
const wispDialers = new Map<string, JsDialer>();
let tailscaleStarted = false;

function codeError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

function wisp(url: string): JsDialer {
  let d = wispDialers.get(url);
  if (!d) {
    d = wispDialer(url);
    wispDialers.set(url, d);
  }
  return d;
}

/** The dialer for everything: the iPhone, the helper, Apple, downloads. */
function dialer(): JsDialer {
  if (!connection) throw codeError("no_connection", "No connection set up: Settings › Connection.");
  switch (connection.mode) {
    case "dev":
      if (!connection.devUrl) throw codeError("no_connection", "Set the development relay URL in Settings › Connection.");
      return wisp(connection.devUrl);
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
        tailscaleIP: n.tailscaleIP,
        online: n.online,
        active: n.active,
      }))
    : [];
  return { ...s, exitNodes, peers: tailscaleStarted ? tailscale.listPeers() : [] };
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
    case "tailscaleSetExitNode":
      await tailscale.setExitNode(req.params.id);
      return tailscaleStatus();
    case "inspectPairingFile":
      return JSON.parse(inspectPairingFile(req.params.bytes));
    case "generateTestPairingFile":
      return generateTestPairingFile();
    case "s1Connect": {
      const { bridgeUrl, host, port, bytes } = req.params;
      const d = bridgeUrl ? bridgeDialer(bridgeUrl) : dialer();
      return JSON.parse(await s1Connect(d, host, port, bytes));
    }
    case "pairViaHelper": {
      const { bridgeUrl, helperHost, helperPort, devicePort, hostName } = req.params;
      const onEvent = (json: string) => emit({ type: "pairing", event: JSON.parse(json) });
      const d = bridgeUrl ? bridgeDialer(bridgeUrl) : dialer();
      return JSON.parse(await pairViaHelper(d, helperHost, helperPort, devicePort, hostName, onEvent));
    }
    case "findPairingPort": {
      const op = `port:${req.params.host}`;
      return findPairingPort(dialer(), req.params.host, req.params.hint, progress(op));
    }
    case "probePairingPorts":
      return probePairingPorts(dialer(), req.params.host, Uint16Array.from(req.params.ports));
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
    case "appleRevokeCertificate":
      return appleRevokeCertificate(dialer(), req.params.state, req.params.teamId, req.params.serial);
    case "answerPrompt":
      answer(req.params.promptId, req.params.answer);
      return null;
    case "inspectIpa":
      return JSON.parse(inspectIpa(req.params.bytes));
    case "fetchBytes":
      return fetchBytes(dialer(), req.params.url, progress(req.params.op));
    case "fetchText":
      return fetchText(dialer(), req.params.url);
    case "installApp": {
      const { target, ipa, request, op } = req.params;
      return withSession(target, async (s) =>
        JSON.parse(await s.installApp(dialer(), ipa, JSON.stringify(request), progress(op))),
      );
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
