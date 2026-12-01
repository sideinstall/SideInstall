<script lang="ts">
  // The iPhones this app can install to, and adding one (pairing in the
  // page, or a pairing file from another tool, as a file or pasted text);
  // then the Apple IDs that sign the apps (AppleIds.svelte).
  import { errorText } from "../engine-client";
  import type { DeviceInfo } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import { app, saveState } from "../state/app-state.svelte";
  import { pairingBytesFromText } from "../state/pairing-text";
  import type { DeviceRecord } from "../state/types";
  import { connectDevice, currentApple, importPairingFile, removeDevice, setDeviceApple } from "./actions";
  import AppleIds from "./AppleIds.svelte";
  import HostPicker from "./HostPicker.svelte";
  import Pair from "./Pair.svelte";

  const s = $derived(app.state);
  const devices = $derived(s?.devices ?? []);
  let infos = $state<Record<string, DeviceInfo>>({});
  let errors = $state<Record<string, string>>({});
  let testing = $state<string | null>(null);
  // "?pair": the pairing helper's QR code opens pairing directly.
  let adding = $state<"pair" | "import" | null>(/[?&]pair\b/.test(location.hash) ? "pair" : null);
  // A QR code scanned while this page is already open (the helper restarted,
  // with a new offer) only changes the hash: start pairing over with it.
  let pairRun = $state(0);
  $effect(() => {
    const onHash = () => {
      if (!/[?&]pair\b/.test(location.hash)) return;
      adding = "pair";
      pairRun++;
      addCard?.scrollIntoView({ block: "start", behavior: "smooth" });
    };
    addEventListener("hashchange", onHash);
    return () => removeEventListener("hashchange", onHash);
  });

  let importName = $state("iPhone");
  let importHost = $state("");
  let importText = $state("");
  let importError = $state<string | null>(null);

  // Settings › Connection's last step ("Go to Add Device") lands here.
  let addCard = $state<HTMLElement>();
  $effect(() => {
    if (addCard && /[?&](add|pair)\b/.test(location.hash)) addCard.scrollIntoView({ block: "start", behavior: "smooth" });
    else if (/[?&]apple\b/.test(location.hash)) document.getElementById("apple-ids")?.scrollIntoView({ block: "start", behavior: "smooth" });
  });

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
    if (d.host === host.trim()) return;
    d.host = host.trim();
    delete infos[d.id];
    await saveState();
  }

  async function remove(d: DeviceRecord) {
    if (!confirm(t("devices.removeConfirm", { name: d.name }))) return;
    await removeDevice(d.id);
  }

  async function importBytes(bytes: Uint8Array) {
    importError = null;
    try {
      await importPairingFile(bytes, importName.trim() || "iPhone", importHost.trim());
      importText = "";
      adding = null;
    } catch (e) {
      importError = errorText(e);
    }
  }

  async function onImportFile(ev: Event) {
    const file = (ev.currentTarget as HTMLInputElement).files?.[0];
    if (file) await importBytes(new Uint8Array(await file.arrayBuffer()));
  }

  async function onImportText() {
    const bytes = pairingBytesFromText(importText);
    if (!bytes) {
      importError = t("import.notPlistText");
      return;
    }
    await importBytes(bytes);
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
          <HostPicker
            value={d.host}
            device={d}
            label={t("devices.host")}
            hint={t("devices.hostHint", { port: d.pairingPort })}
            disabled={testing !== null}
            onchange={(h) => setHost(d, h)}
          />
          {#if (s?.appleAccounts.length ?? 0) > 0}
            {@const fallback = currentApple()}
            <label class="apple-pick">
              <span>{t("devices.appleId")}</span>
              <select value={d.appleId && s?.appleAccounts.some((a) => a.email === d.appleId) ? d.appleId : ""} onchange={(e) => setDeviceApple(d, (e.currentTarget as HTMLSelectElement).value)}>
                <option value="">{t("devices.appleDefault", { email: fallback?.email ?? "?" })}</option>
                {#each s?.appleAccounts ?? [] as a (a.email)}
                  <option value={a.email}>{a.name ? `${a.name} (${a.email})` : a.email}</option>
                {/each}
              </select>
            </label>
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

  <section class="card add" bind:this={addCard}>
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
      <HostPicker
        value={importHost}
        device={{ name: importName, model: "" }}
        label={t("devices.host")}
        onchange={(h) => (importHost = h)}
      />
      <label>
        <span>{t("devices.file")}</span>
        <input type="file" onchange={onImportFile} />
        <small class="muted">{t("devices.fileHint")}</small>
      </label>
      <div class="paste">
        <label for="pairing-text"><span>{t("import.pasteTitle")}</span></label>
        <textarea
          id="pairing-text"
          bind:value={importText}
          placeholder={'<?xml version="1.0" …'}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
        ></textarea>
        <small class="muted">{t("import.pasteHint")}</small>
        <div class="actions">
          <button class="button small" type="button" disabled={!importText.trim()} onclick={onImportText}>{t("import.pasteImport")}</button>
        </div>
      </div>
      {#if importError}<p class="bad">{importError}</p>{/if}
    {/if}
  </section>

  {#if adding === "pair"}
    {#key pairRun}
      <Pair onPaired={() => (adding = null)} />
    {/key}
  {/if}

  <!-- "?apple": the Apps page's setup list sends people here to add one. -->
  <AppleIds openAdd={/[?&]apple\b/.test(location.hash) && !s?.appleAccounts.length} />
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

  input[type="text"],
  textarea {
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

  textarea {
    min-height: 120px;
    padding: 10px 12px;
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.8rem;
    color: var(--text);
    resize: vertical;
  }

  .paste {
    display: grid;
    gap: 6px;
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

  .bad {
    color: var(--danger);
  }

  .apple-pick {
    display: grid;
    gap: 6px;
  }

  .apple-pick > span {
    font-weight: 600;
    font-size: 0.9rem;
  }

  .apple-pick select {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }
</style>
