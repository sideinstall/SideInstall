// Messages between the UI thread and the engine Worker. Only plain,
// structured-cloneable data crosses this boundary.

export type EngineRequest = { id: number } & (
  | { method: "version"; params: Record<string, never> }
  | { method: "setVerbose"; params: { verbose: boolean } }
  | { method: "inspectPairingFile"; params: { bytes: Uint8Array } }
  | { method: "generateTestPairingFile"; params: Record<string, never> }
  | { method: "s1Connect"; params: { bridgeUrl: string; host: string; port: number; bytes: Uint8Array } }
  | {
      method: "pairViaHelper";
      params: { bridgeUrl: string; helperHost: string; helperPort: number; devicePort: number; hostName: string };
    }
);

export type EngineMethod = EngineRequest["method"];
export type ParamsOf<M extends EngineMethod> = Extract<EngineRequest, { method: M }>["params"];

export interface EngineError {
  message: string;
  code?: string;
  step?: string;
}

export type EngineResponse =
  | { type: "response"; id: number; ok: true; result: unknown }
  | { type: "response"; id: number; ok: false; error: EngineError };

/** Progress of `pairViaHelper`, in order. */
export type PairingEvent =
  | { stage: "advertising"; helper: string; hostName: string }
  | { stage: "device_connected"; deviceIp: string }
  | { stage: "code"; code: string }
  | { stage: "paired" };

export type EngineEvent = { type: "log"; line: string } | { type: "pairing"; event: PairingEvent };

export interface PairingFileSummary {
  kind: "rppairing" | "composite" | "lockdown_only" | "pymobiledevice3" | "unknown" | "unreadable";
  usable: boolean;
  identifier?: string | null;
  hasAltIrk?: boolean;
  udid?: string | null;
  error?: string;
}

export interface S1Result {
  tunnel: { clientAddress: string; serverAddress: string; mtu: number; rsdPort: number };
  rsd: { uuid: string; protocolVersion: number; serviceCount: number; services: string[] };
}

export interface PairResult {
  /** Base64 of the RPPairing plist. Holds the host's private key. */
  pairingFile: string;
  identifier: string;
  hostName: string;
  hostAltIrk: string;
  deviceIp: string;
  device: { name: string; model: string; udid: string };
}

/** What each method resolves with. */
export interface EngineResults {
  version: string;
  setVerbose: null;
  inspectPairingFile: PairingFileSummary;
  generateTestPairingFile: Uint8Array;
  s1Connect: S1Result;
  pairViaHelper: PairResult;
}
