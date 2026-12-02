<script lang="ts">
  // The Wisp relay tab of the connection panel: the relay's link (its QR
  // code, scanned here or by the Camera app) or a wss:// address, and how
  // to run one (RelayHelper). "settings": the page's own connection;
  // "pair": a relay for pairing, beside the page's own connection.
  import { untrack } from "svelte";
  import { formatHostPort } from "../../lib/host-port";
  import { t } from "../../lib/i18n";
  import type { RelayPurpose } from "../../lib/relay-command";
  import { parseRelayLink } from "../../lib/relay-rtc";
  import QrScanner from "../QrScanner.svelte";
  import RelayHelper from "./RelayHelper.svelte";

  let {
    value = $bindable(""),
    use,
    purpose,
    disabled = false,
    onchange,
    onscanned,
  }: {
    value?: string;
    use: "settings" | "pair";
    /** What a relay run from the helper does, to start with. */
    purpose: RelayPurpose;
    disabled?: boolean;
    onchange?: () => void;
    /** A QR code was scanned here (the camera was used). */
    onscanned?: (text: string) => void;
  } = $props();

  let scanning = $state(false);
  // Where the helper is, open at first when there is no relay yet.
  let helperOpen = $state(untrack(() => !value.trim()));
  const link = $derived(parseRelayLink(value));
  const isWebSocket = $derived(/^wss?:\/\//i.test(value.trim()));

  function scanned(text: string) {
    scanning = false;
    value = text;
    onchange?.();
    onscanned?.(text);
  }
</script>

<div class="pane">
  <p class="muted">{t(use === "pair" ? "pair.relay.intro" : "conn.wispIntro")}</p>
  <label>
    <span>{t(use === "pair" ? "pair.link.label" : "conn.wispUrl")}</span>
    <div class="row">
      <input
        type="text"
        class="mono"
        bind:value
        placeholder={use === "pair" ? "https://…/#/devices?pair&relay=…&rtc=…" : "https://…/#/settings?relay=…&rtc=…  /  wss://…/wisp/"}
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        {disabled}
        onchange={() => onchange?.()}
      />
      <button class="button secondary small icon" type="button" {disabled} onclick={() => (scanning = true)} aria-label={t("pair.link.scan")} title={t("pair.link.scan")}>
        <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
          <path d="M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M20 16v2a2 2 0 0 1-2 2h-2M8 20H6a2 2 0 0 1-2-2v-2" />
          <rect x="8" y="8" width="8" height="8" rx="1" />
        </svg>
      </button>
    </div>
    <small class="muted">{t(use === "pair" ? "pair.link.hint" : "conn.wispHint")}</small>
  </label>
  {#if value.trim() && !link && !(use === "settings" && isWebSocket)}
    <p class="warn small">{t("pair.link.bad")}</p>
  {:else if link}
    <p class="ok small">{t("pair.link.rtc", { hosts: link.candidates.map((c) => formatHostPort(c, -1)).join(" · ") })}</p>
    {#if use === "pair" && !link.pairing}<p class="muted small">{t("pair.link.fullRelay")}</p>{/if}
    {#if use === "settings" && link.pairing}<p class="warn small">{t("conn.wispPairingOnly")}</p>{/if}
  {/if}

  <details bind:open={helperOpen}>
    <summary>{t("relay.helper.title")}</summary>
    <RelayHelper {purpose} />
  </details>
</div>

{#if scanning}
  <QrScanner
    title={t("pair.link.scanTitle")}
    accept={(text) => parseRelayLink(text) !== null}
    onResult={scanned}
    onClose={() => (scanning = false)}
  />
{/if}

<style>
  .pane,
  label,
  details {
    display: grid;
    gap: 8px;
  }

  label > span {
    font-weight: 600;
    font-size: 0.9rem;
  }

  summary {
    cursor: pointer;
    color: var(--accent);
  }

  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 8px;
    align-items: center;
  }

  input {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.85rem;
  }

  .icon {
    padding: 0 12px;
  }

  .button.small {
    min-height: var(--tap);
  }

  p {
    margin: 0;
  }

  small,
  .small {
    font-size: 0.85rem;
  }

  .ok {
    color: var(--success);
  }

  .warn {
    color: var(--warning);
  }
</style>
