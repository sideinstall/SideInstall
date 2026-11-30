<script lang="ts">
  // The iPhones this app can install to, and adding one (pairing in the
  // page, or a pairing file from another tool).
  import { errorText } from "../engine-client";
  import type { DeviceInfo, TailnetPeer } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import { app, saveState } from "../state/app-state.svelte";
  import type { DeviceRecord } from "../state/types";
  import { connectDevice, importPairingFile, removeDevice, tailnetChoices, tailnetPeers } from "./actions";
  import Pair from "./Pair.svelte";

  const s = $derived(app.state);
  const devices = $derived(s?.devices ?? []);
  let infos = $state<Record<string, DeviceInfo>>({});
  let errors = $state<Record<string, string>>({});
  let testing = $state<string | null>(null);
  let adding = $state<"pair" | "import" | null>(null);

  let importName = $state("iPhone");
  let importHost = $state("");
  let importError = $state<string | null>(null);

  // Mode A: the tailnet's iPhones (or Apple TVs), to pick the device's 100.x.
  // Only a list: nothing is probed until you test the address you picked.
  const tailnetMode = $derived(s?.connection.mode === "tailscale");
  let peers = $state<TailnetPeer[] | null>(null);
  let peersError = $state<string | null>(null);
  let loadingPeers = $state(false);

  $effect(() => {
    if (tailnetMode) void loadPeers();
  });

  async function loadPeers() {
    loadingPeers = true;
    peersError = null;
    try {
      peers = await tailnetPeers();
    } catch (e) {
      peers = null;
      peersError = errorText(e);
    } finally {
      loadingPeers = false;
    }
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
                {@const choices = tailnetChoices(d, peers)}
                <small class="muted">{choices.length ? t("tailnet.pick") : t("tailnet.noIphone")}</small>
                <div class="chips">
                  {#each choices as p (p.ip)}
                    <button
                      type="button"
                      class="chip"
                      class:active={d.host === p.ip}
                      class:offline={!p.online}
                      disabled={testing !== null}
                      onclick={() => setHost(d, p.ip)}
                    >
                      {p.name} <span class="mono">{p.ip}</span>{#if !p.online}<span class="tag">{t("tailnet.offline")}</span>{/if}
                    </button>
                  {/each}
                  <button type="button" class="chip refresh" disabled={loadingPeers} onclick={loadPeers}>
                    {loadingPeers ? t("tailnet.loading") : t("tailnet.refresh")}
                  </button>
                </div>
              {:else if peersError}
                <small class="muted">{peersError}</small>
              {:else if loadingPeers}
                <small class="muted">{t("tailnet.connecting")}</small>
              {/if}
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
            <button class="button small" type="button" disabled={testing !== null || !d.host} onclick={() => test(d)}>
              {testing === d.id ? t("devices.testing") : t("devices.test")}
            </button>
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
    <Pair onPaired={() => (adding = null)} />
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

  .chip.offline {
    opacity: 0.6;
  }

  .chip.refresh {
    border-style: dashed;
    color: var(--accent);
  }

  .tag {
    margin-left: 6px;
    font-size: 0.75rem;
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.8rem;
  }

  .bad {
    color: var(--danger);
  }
</style>
