/// <reference lib="webworker" />
// engine Worker: hosts the Rust core (siw-engine) and its JS glue.

import init, {
  generateTestPairingFile,
  initLogging,
  inspectPairingFile,
  pairViaHelper,
  s1Connect,
  version,
} from "../engine-pkg/siw_engine";
import { bridgeDialer } from "./bridge-dialer";
import type { EngineEvent, EngineRequest, EngineResponse } from "../engine-client/protocol";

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

async function handle(req: EngineRequest): Promise<unknown> {
  switch (req.method) {
    case "version":
      return version();
    case "setVerbose":
      initLogging(req.params.verbose);
      return null;
    case "inspectPairingFile":
      return JSON.parse(inspectPairingFile(req.params.bytes));
    case "generateTestPairingFile":
      return generateTestPairingFile();
    case "s1Connect": {
      const { bridgeUrl, host, port, bytes } = req.params;
      return JSON.parse(await s1Connect(bridgeDialer(bridgeUrl), host, port, bytes));
    }
    case "pairViaHelper": {
      const { bridgeUrl, helperHost, helperPort, devicePort, hostName } = req.params;
      const onEvent = (json: string) => emit({ type: "pairing", event: JSON.parse(json) });
      return JSON.parse(await pairViaHelper(bridgeDialer(bridgeUrl), helperHost, helperPort, devicePort, hostName, onEvent));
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
    const err = e as { message?: string; code?: string; step?: string };
    res = {
      type: "response",
      id: req.id,
      ok: false,
      error: { message: err?.message ?? String(e), code: err?.code, step: err?.step },
    };
  }
  self.postMessage(res);
};
