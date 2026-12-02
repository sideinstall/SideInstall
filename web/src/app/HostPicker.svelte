<script lang="ts">
  // A device's address: picked from the hosts the connection knows (the
  // tailnet's nodes in Mode A, the relay's PEERS (over its Wisp connection) in Wisp and dev
  // mode) or typed in. Picking never dials anything; testing the address
  // does that.
  import { engine } from "../engine-client";
  import type { NetworkPeer } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import { app } from "../state/app-state.svelte";
  import { pickList, suggestHost } from "../worker/tailnet-peers";
  import { networkPeers, type PeerList } from "./actions";

  let {
    value,
    device,
    label,
    hint = "",
    placeholder = "192.168.1.23 / 100.x.y.z",
    disabled = false,
    fill = true,
    onchange,
  }: {
    value: string;
    /** What the address is for: its name and model pick the likeliest hosts. */
    device: { name: string; model: string };
    label: string;
    hint?: string;
    placeholder?: string;
    disabled?: boolean;
    /** Fill an empty address with the suggestion once the list is in. */
    fill?: boolean;
    onchange: (host: string) => void;
  } = $props();

  const MANUAL = "__manual";
  const mode = $derived(app.state?.connection.mode);
  const relayUrl = $derived(mode === "wisp" ? app.state?.connection.wispUrl : app.state?.connection.devUrl);
  let list = $state<PeerList | null>(null);
  let loading = $state(false);
  /** "auto": the list when the address is in it (or empty), else the text field. */
  let view = $state<"auto" | "list" | "manual">("auto");

  async function load() {
    loading = true;
    try {
      list = await networkPeers();
    } finally {
      loading = false;
    }
  }

  // Reload when the connection changes, and when Tailscale comes up.
  $effect(() => {
    void mode;
    void relayUrl;
    void load();
  });
  $effect(() =>
    engine.onTailscale((e) => {
      if (e.state?.phase === "running") void load();
    }),
  );

  const matching = $derived(list ? pickList(list.peers, { ...device, host: value }) : []);
  const others = $derived(list ? list.peers.filter((p) => !matching.includes(p)) : []);
  const inList = $derived(!!list?.peers.some((p) => p.ip === value));
  const suggestion = $derived(list ? suggestHost(list.peers, device, list.exitNodeIp) : "");
  const showSelect = $derived(!!list?.peers.length && (view === "list" || (view === "auto" && (inList || !value))));

  $effect(() => {
    if (fill && !value && suggestion) onchange(suggestion);
  });

  function optionText(p: NetworkPeer): string {
    const parts = [`${p.name} · ${p.ip}`];
    if (p.ip === list?.exitNodeIp) parts.push(t("host.exitNode"));
    // The OS says why a host is under "other hosts" (an Apple TV for an iPhone, a Mac).
    if (p.os && !matching.includes(p)) parts.push(p.os);
    if (!p.online) parts.push(t("tailnet.offline"));
    return parts.join(" · ");
  }

  function picked(ev: Event) {
    const v = (ev.currentTarget as HTMLSelectElement).value;
    if (v === MANUAL) {
      view = "manual";
      return;
    }
    view = "auto";
    onchange(v);
  }

  const status = $derived.by(() => {
    if (!list) return "";
    if (list.waiting) return t("tailnet.connecting");
    if (list.note) return list.note;
    if (list.source === "tailnet") {
      return list.exitNodeName ? t("host.fromTailnetExit", { exit: list.exitNodeName }) : t("host.fromTailnet");
    }
    return t("host.fromRelay");
  });
</script>

<label class="host">
  <span>{label}</span>
  {#if showSelect}
    <select value={inList ? value : ""} {disabled} onchange={picked}>
      {#if !inList}<option value="" disabled>{t("host.choose")}</option>{/if}
      {#if matching.length}
        <optgroup label={t("host.matching")}>
          {#each matching as p (p.ip)}<option value={p.ip}>{optionText(p)}</option>{/each}
        </optgroup>
      {/if}
      {#if others.length}
        <optgroup label={t("host.others")}>
          {#each others as p (p.ip)}<option value={p.ip}>{optionText(p)}</option>{/each}
        </optgroup>
      {/if}
      <option value={MANUAL}>{t("host.manual")}</option>
    </select>
  {:else}
    <input
      type="text"
      inputmode="decimal"
      autocomplete="off"
      spellcheck="false"
      {value}
      {placeholder}
      {disabled}
      onchange={(e) => onchange((e.currentTarget as HTMLInputElement).value.trim())}
    />
  {/if}
  <span class="foot">
    {#if hint}<small class="muted">{hint}</small>{/if}
    {#if status}<small class="muted">{status}</small>{/if}
    {#if list?.peers.length && !showSelect}
      <button type="button" class="link" {disabled} onclick={() => (view = "list")}>
        {t("host.fromList")}
      </button>
    {/if}
    {#if list && !list.waiting}
      <button type="button" class="link" disabled={loading || disabled} onclick={load}>{t("tailnet.refresh")}</button>
    {/if}
  </span>
</label>

<style>
  .host {
    display: grid;
    gap: 6px;
  }

  .host > span:first-child {
    font-weight: 600;
    font-size: 0.9rem;
  }

  input,
  select {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }

  .foot {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    align-items: baseline;
  }

  small {
    font-size: 0.82rem;
  }

  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    font-size: 0.82rem;
  }
</style>
