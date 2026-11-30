<script lang="ts">
  // The iPhones this app can install to, and adding one (pairing in the
  // page, or a pairing file from another tool).
  import { errorText } from "../engine-client";
  import type { DeviceInfo, TailnetPeer } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import { app, saveState } from "../state/app-state.svelte";
  import type { DeviceRecord } from "../state/types";
  import {
    connectDevice,
    findOnTailnet,
    importPairingFile,
    removeDevice,
    tailnetCandidates,
    tailnetPeers,
  } from "./actions";
  import Pair from "./Pair.svelte";

  const s = $derived(app.state);
  const devices = $derived(s?.devices ?? []);
  let infos = $state<Record<string, DeviceInfo>>({});
  let errors = $state<Record<string, string>>({});
  let testing = $state<string | null>(null);
  let finding = $state<string | null>(null);
  const busy = $derived(testing !== null || finding !== null);
  let adding = $state<"pair" | "import" | null>(null);

  let importName = $state("iPhone");
  let importHost = $state("");
  let importError = $state<string | null>(null);

  // Mode A: the tailnet's nodes, to find the iPhone's 100.x.
  const tailnetMode = $derived(s?.connection.mode === "tailscale");
  let peers = $state<TailnetPeer[] | null>(null);
  let peersError = $state<string | null>(null);
  let findStep = $state<Record<string, string>>({});
  let found = $state<Record<string, string>>({});

  $effect(() => {
    if (tailnetMode) void loadPeers();
  });

  async function loadPeers() {
    peersError = null;
    try {
      peers = await tailnetPeers();
    } catch (e) {
      peers = null;
      peersError = errorText(e);
    }
  }

  async function find(d: DeviceRecord) {
    finding = d.id;
    delete errors[d.id];
    delete found[d.id];
    delete infos[d.id];
    try {
      const r = await findOnTailnet(d, (text) => (findStep[d.id] = text));
      infos[d.id] = r.info;
      found[d.id] = t("tailnet.found", { name: r.peer.name, ip: r.peer.ip, port: r.port });
    } catch (e) {
      errors[d.id] = errorText(e);
    } finally {
      finding = null;
      delete findStep[d.id];
      void loadPeers();
    }
  }

  /** After pairing in Mode A, look for the new iPhone's tailnet address right away. */
  function paired() {
    adding = null;
    const d = devices.find((x) => x.id === s?.currentDeviceId);
    if (tailnetMode && d) void find(d);
  }

  async function test(d: DeviceRecord) {
    testing = d.id;
    delete errors[d.id];
    delete infos[d.id];
    try {
      infos[d.id] = await connectDevice(d);
    } catch (e) {
      errors[d.id] = errorText(e);
    } finally {
      testing = null;
    }
  }

  async function makeCurrent(d: DeviceRecord) {
    if (!s) return;
    s.currentDeviceId = d.id;
    await saveState();
  }

  async function setHost(d: DeviceRecord, host: string) {
    d.host = host.trim();
    await saveState();
  }

  async function remove(d: DeviceRecord) {
    if (!confirm(t("devices.removeConfirm", { name: d.name }))) return;
    await removeDevice(d.id);
  }

  async function onImport(ev: Event) {
    const file = (ev.currentTarget as HTMLInputElement).files?.[0];
    if (!file) return;
    importError = null;
    try {
      await importPairingFile(new Uint8Array(await file.arrayBuffer()), importName.trim() || "iPhone", importHost.trim());
      adding = null;
    } catch (e) {
      importError = errorText(e);
    }
  }
</script>

<div class="page-devices">
  {#if devices.length}
    <ul class="list">
      {#each devices as d (d.id)}
        <li class="card device">
          <div class="row">
            <label class="current">
              <input type="radio" name="current" checked={s?.currentDeviceId === d.id} onchange={() => makeCurrent(d)} />
              <span><strong>{d.name}</strong> <span class="muted">{d.model}</span></span>
            </label>
          </div>
          <label>
            <span>{t("devices.host")}</span>
            <input
              type="text"
              inputmode="decimal"
              value={d.host}
              placeholder="192.168.1.23 / 100.x.y.z"
              onchange={(e) => setHost(d, (e.currentTarget as HTMLInputElement).value)}
            />
            <small class="muted">{t("devices.hostHint", { port: d.pairingPort })}</small>
          </label>
          {#if tailnetMode}
            <div class="tailnet">
              {#if peers}
                {@const choices = tailnetCandidates(d, peers)}
                {#if choices.length}
                  <small class="muted">{t("tailnet.pick")}</small>
                  <div class="chips">
                    {#each choices as p (p.ip)}
                      <button
                        type="button"
                        class="chip"
                        class:active={d.host === p.ip}
                        disabled={busy}
                        onclick={() => setHost(d, p.ip)}
                      >
                        {p.name} <span class="mono">{p.ip}</span>
                      </button>
                    {/each}
                  </div>
                {:else}
                  <small class="muted">{t("tailnet.noIphone")}</small>
                {/if}
              {:else if peersError}
                <small class="muted">{peersError}</small>
              {/if}
              {#if findStep[d.id]}<small class="muted">{findStep[d.id]}</small>{/if}
              {#if found[d.id]}<p class="ok">{found[d.id]}</p>{/if}
            </div>
          {/if}
          {#if infos[d.id]}
            <p class="ok">
              {t("devices.connected", {
                os: infos[d.id].osVersion ?? "?",
                n: infos[d.id].serviceCount,
              })}
            </p>
          {/if}
          {#if errors[d.id]}<p class="bad">{errors[d.id]}</p>{/if}
          <div class="actions">
            <button class="button small" type="button" disabled={busy || (!d.host && !tailnetMode)} onclick={() => test(d)}>
              {testing === d.id ? t("devices.testing") : t("devices.test")}
            </button>
            {#if tailnetMode}
              <button class="button secondary small" type="button" disabled={busy || !peers} onclick={() => find(d)}>
                {finding === d.id ? t("tailnet.finding") : t("tailnet.find")}
              </button>
            {/if}
            <button class="button secondary small" type="button" onclick={() => remove(d)}>{t("devices.remove")}</button>
          </div>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="muted intro">{t("devices.none")}</p>
  {/if}

  <section class="card add">
    <h2>{t("devices.add")}</h2>
    <div class="actions">
      <button class="button" class:secondary={adding !== "pair"} type="button" onclick={() => (adding = adding === "pair" ? null : "pair")}>
        {t("devices.addPair")}
      </button>
      <button class="button" class:secondary={adding !== "import"} type="button" onclick={() => (adding = adding === "import" ? null : "import")}>
        {t("devices.addImport")}
      </button>
    </div>
    {#if adding === "import"}
      <label>
        <span>{t("devices.name")}</span>
        <input type="text" bind:value={importName} />
      </label>
      <label>
        <span>{t("devices.host")}</span>
        <input type="text" inputmode="decimal" bind:value={importHost} placeholder="192.168.1.23" />
      </label>
      <label>
        <span>{t("devices.file")}</span>
        <input type="file" onchange={onImport} />
        <small class="muted">{t("devices.fileHint")}</small>
      </label>
      {#if importError}<p class="bad">{importError}</p>{/if}
    {/if}
  </section>

  {#if adding === "pair"}
    <Pair onPaired={paired} />
  {/if}
</div>

<style>
  .page-devices {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  h2,
  p {
    margin: 0;
  }

  .intro {
    margin: 0 4px;
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 12px;
  }

  .device,
  .add {
    display: grid;
    gap: 10px;
  }

  label {
    display: grid;
    gap: 6px;
  }

  label > span {
    font-weight: 600;
    font-size: 0.9rem;
  }

  .current {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: var(--tap);
  }

  .current input {
    width: 22px;
    height: 22px;
  }

  .current span {
    font-weight: 400;
  }

  input[type="text"] {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
  }

  small {
    font-size: 0.82rem;
  }

  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .button.small {
    min-height: 36px;
    padding: 0 12px;
  }

  .ok {
    color: var(--success);
  }

  .tailnet {
    display: grid;
    gap: 6px;
  }

  .chips {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }

  .chip {
    min-height: 36px;
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 999px;
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: 0.9rem;
  }

  .chip.active {
    border-color: var(--accent);
    color: var(--accent);
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.8rem;
  }

  .bad {
    color: var(--danger);
  }
</style>
