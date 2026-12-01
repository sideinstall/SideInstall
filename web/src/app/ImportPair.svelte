<script lang="ts">
  // Devices › Add an iPhone › Import Pair: a pairing file another tool made,
  // as a file or pasted text. Before iOS 27 there's no wireless pairing, so
  // this is the way in: a USB tool on a computer makes the file.
  import { errorText } from "../engine-client";
  import { t } from "../lib/i18n";
  import { WIRELESS_PAIRING_IOS } from "../lib/ios-version";
  import { pairingBytesFromText } from "../state/pairing-text";
  import { importPairingFile } from "./actions";
  import HostPicker from "./HostPicker.svelte";

  let { ios, onDone }: { ios: number | null; onDone: () => void } = $props();

  let name = $state("iPhone");
  let host = $state("");
  let text = $state("");
  let failure = $state<string | null>(null);

  async function importBytes(bytes: Uint8Array) {
    failure = null;
    try {
      await importPairingFile(bytes, name.trim() || "iPhone", host.trim());
      text = "";
      onDone();
    } catch (e) {
      failure = errorText(e);
    }
  }

  async function onFile(ev: Event) {
    const file = (ev.currentTarget as HTMLInputElement).files?.[0];
    if (file) await importBytes(new Uint8Array(await file.arrayBuffer()));
  }

  async function onText() {
    const bytes = pairingBytesFromText(text);
    if (!bytes) {
      failure = t("import.notPlistText");
      return;
    }
    await importBytes(bytes);
  }
</script>

<div class="import">
  <p class="muted">
    {ios !== null && ios < WIRELESS_PAIRING_IOS ? t("importPair.introOld", { v: ios }) : t("importPair.intro")}
  </p>
  <ul class="tools">
    <li>
      <a href="https://github.com/nab138/iloader" target="_blank" rel="noopener">iLoader</a>
      <span class="muted">{t("importPair.iloader")}</span>
    </li>
    <li>
      <a href="https://github.com/jkcoxson/idevice_pair" target="_blank" rel="noopener">idevice_pair</a>
      <span class="muted">{t("importPair.idevicePair")}</span>
    </li>
    <li>
      <span>SideStore</span>
      <span class="muted">{t("importPair.sidestore")}</span>
    </li>
  </ul>

  <label>
    <span>{t("devices.name")}</span>
    <input type="text" bind:value={name} />
  </label>
  <HostPicker value={host} device={{ name, model: "" }} label={t("devices.host")} onchange={(h) => (host = h)} />
  <label>
    <span>{t("devices.file")}</span>
    <input type="file" onchange={onFile} />
    <small class="muted">{t("devices.fileHint")}</small>
  </label>
  <div class="paste">
    <label for="pairing-text"><span>{t("import.pasteTitle")}</span></label>
    <textarea
      id="pairing-text"
      bind:value={text}
      placeholder={'<?xml version="1.0" …'}
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
    ></textarea>
    <small class="muted">{t("import.pasteHint")}</small>
    <div class="actions">
      <button class="button small" type="button" disabled={!text.trim()} onclick={onText}>{t("import.pasteImport")}</button>
    </div>
  </div>
  {#if failure}<p class="bad">{failure}</p>{/if}
</div>

<style>
  .import {
    display: grid;
    gap: 12px;
  }

  p {
    margin: 0;
  }

  .tools {
    margin: 0;
    padding-left: 20px;
    display: grid;
    gap: 6px;
  }

  .tools li > span:first-child,
  .tools a {
    font-weight: 600;
    margin-right: 6px;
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
  textarea {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
  }

  textarea {
    min-height: 120px;
    padding: 10px 12px;
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.8rem;
    color: var(--text);
    resize: vertical;
  }

  small {
    font-size: 0.82rem;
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

  .bad {
    color: var(--danger);
  }
</style>
