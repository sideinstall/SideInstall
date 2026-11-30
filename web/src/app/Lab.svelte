<script lang="ts">
  import { engine, EngineCallError } from "../engine-client";
  import type { PairingFileSummary, S1Result } from "../engine-client/protocol";
  import { t, type I18nKey } from "../lib/i18n";
  import { pairingStore } from "../state/pairing.svelte";

  // Non-secret fields are remembered; the pairing file never is.
  const saved = JSON.parse(localStorage.getItem("siw.lab") ?? "{}") as {
    bridgeUrl?: string;
    host?: string;
    port?: number;
  };

  let bridgeUrl = $state(saved.bridgeUrl ?? "ws://127.0.0.1:8787/tcp");
  let host = $state(saved.host ?? "");
  let port = $state(saved.port ?? 49152);
  let verbose = $state(false);
  let fileName = $state("");
  let fileBytes: Uint8Array | null = null;
  let summary = $state<PairingFileSummary | null>(null);
  let running = $state(false);
  let result = $state<S1Result | null>(null);
  let failure = $state<string | null>(null);
  let log = $state<string[]>([]);

  const MAX_LOG = 500;

  $effect(() => {
    localStorage.setItem("siw.lab", JSON.stringify({ bridgeUrl, host, port }));
  });

  $effect(() => {
    const off = engine.onLog((line) => {
      log = [...log.slice(-(MAX_LOG - 1)), line];
    });
    return off;
  });

  $effect(() => {
    engine.call("setVerbose", { verbose });
  });

  // A pairing file just made on the Devices page: use it and its iPhone.
  const made = pairingStore.current;
  if (made) {
    fileBytes = made.bytes.slice();
    fileName = made.fileName;
    host = made.deviceIp;
    port = 49152;
    bridgeUrl = made.bridgeUrl;
    engine.call("inspectPairingFile", { bytes: made.bytes.slice() }).then((s) => (summary = s));
  }

  async function onFile(ev: Event) {
    const file = (ev.currentTarget as HTMLInputElement).files?.[0];
    summary = null;
    fileBytes = null;
    fileName = file?.name ?? "";
    if (!file) return;
    fileBytes = new Uint8Array(await file.arrayBuffer());
    // Send a copy so our own buffer stays usable for the connect call.
    summary = await engine.call("inspectPairingFile", { bytes: fileBytes.slice() });
  }

  async function useTestFile() {
    fileBytes = await engine.call("generateTestPairingFile", {});
    fileName = t("lab.testFile");
    summary = await engine.call("inspectPairingFile", { bytes: fileBytes.slice() });
  }

  const canConnect = $derived(!running && !!summary?.usable && host.trim() !== "" && port > 0);

  async function connect() {
    if (!fileBytes) return;
    running = true;
    result = null;
    failure = null;
    try {
      result = await engine.call("s1Connect", {
        bridgeUrl,
        host: host.trim(),
        port: Number(port),
        bytes: fileBytes.slice(),
      });
    } catch (e) {
      const err = e instanceof EngineCallError ? e : new EngineCallError({ message: String(e) });
      failure = t("lab.failed", { step: err.step ?? "?", message: err.message });
    } finally {
      running = false;
    }
  }

  function kindLabel(kind: PairingFileSummary["kind"]): string {
    return t(`kind.${kind}` as I18nKey);
  }
</script>

<div class="lab">
  <section class="column">
    <p class="muted intro">{t("lab.intro")}</p>

    <form
      class="card form"
      onsubmit={(e) => {
        e.preventDefault();
        connect();
      }}
    >
      <label>
        <span>{t("lab.bridge")}</span>
        <input type="url" bind:value={bridgeUrl} autocomplete="off" spellcheck="false" />
        <small class="muted">{t("lab.bridgeHint")}</small>
      </label>

      <div class="row">
        <label class="grow">
          <span>{t("lab.host")}</span>
          <input
            type="text"
            bind:value={host}
            inputmode="decimal"
            placeholder="192.168.1.23"
            autocomplete="off"
            spellcheck="false"
          />
        </label>
        <label class="port">
          <span>{t("lab.port")}</span>
          <input type="number" bind:value={port} min="1" max="65535" inputmode="numeric" />
        </label>
      </div>

      <label>
        <span>{t("lab.file")}</span>
        <input class="file" type="file" onchange={onFile} />
        <button class="button secondary small" type="button" onclick={useTestFile}>{t("lab.useTestFile")}</button>
        <small class="muted">{t("lab.testFileHint")}</small>
        {#if summary}
          <small class:ok={summary.usable} class:bad={!summary.usable}>
            {fileName}：{kindLabel(summary.kind)}
          </small>
        {/if}
        <small class="muted">{t("lab.privacy")}</small>
      </label>

      <div class="actions">
        <button class="button" type="submit" disabled={!canConnect}>
          {running ? t("lab.running") : t("lab.connect")}
        </button>
        <label class="toggle">
          <input type="checkbox" bind:checked={verbose} />
          <span>{t("lab.verbose")}</span>
        </label>
      </div>
    </form>

    {#if result || failure}
      <div class="card outcome" aria-live="polite">
        <h2>{t("lab.result")}</h2>
        {#if failure}
          <p class="bad">{failure}</p>
        {/if}
        {#if result}
          <p class="ok">{t("lab.ok", { n: result.rsd.serviceCount })}</p>
          <h3>{t("lab.tunnel")}</h3>
          <p class="mono">
            {result.tunnel.clientAddress} → {result.tunnel.serverAddress} · MTU {result.tunnel.mtu} · RSD :{result
              .tunnel.rsdPort}
          </p>
          <h3>{t("lab.services")}</h3>
          <ul class="mono services">
            {#each result.rsd.services as name (name)}
              <li>{name}</li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  </section>

  <section class="column">
    <div class="card logcard">
      <div class="loghead">
        <h2>{t("lab.log")}</h2>
        <button class="button secondary small" type="button" onclick={() => (log = [])}>{t("lab.clear")}</button>
      </div>
      <pre class="log">{log.join("\n")}</pre>
    </div>
  </section>
</div>

<style>
  .lab {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  /* wide: form and log side by side */
  @media (min-width: 1100px) {
    .lab {
      max-width: none;
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
      align-items: start;
    }
  }

  .column {
    display: grid;
    gap: 16px;
    min-width: 0;
  }

  .intro {
    margin: 0 4px;
  }

  .form {
    display: grid;
    gap: 14px;
  }

  label {
    display: grid;
    gap: 6px;
  }

  label > span {
    font-weight: 600;
    font-size: 0.9rem;
  }

  input[type="text"],
  input[type="url"],
  input[type="number"] {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
  }

  .file {
    min-height: var(--tap);
  }

  .row {
    display: grid;
    gap: 14px;
    grid-template-columns: minmax(0, 1fr) 7.5rem;
  }

  small {
    font-size: 0.82rem;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 16px;
  }

  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: var(--tap);
  }

  .toggle input {
    width: 22px;
    height: 22px;
  }

  h2 {
    margin: 0 0 8px;
    font-size: 1.05rem;
  }

  h3 {
    margin: 14px 0 4px;
    font-size: 0.9rem;
    color: var(--text-2);
  }

  .ok {
    color: var(--success);
  }

  .bad {
    color: var(--danger);
  }

  .mono,
  .log {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.8rem;
  }

  .services {
    margin: 0;
    padding-left: 18px;
    columns: 2 14rem;
  }

  .loghead {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .button.small {
    min-height: 36px;
    padding: 0 12px;
  }

  .log {
    margin: 8px 0 0;
    min-height: 8rem;
    max-height: 55vh;
    overflow: auto;
    white-space: pre-wrap;
    word-break: break-word;
  }
</style>
