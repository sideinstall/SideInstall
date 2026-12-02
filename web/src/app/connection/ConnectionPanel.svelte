<script lang="ts">
  // How the page reaches a device: one panel, used in Settings › Connection
  // (the page's own connection) and in Pair › Another Relay (a relay for
  // pairing, beside it). A tab per way: Tailscale in the page, a Wisp relay;
  // another way would be another tab here. `tabs` says which are offered (a
  // tab bar only with more than one).
  import { t } from "../../lib/i18n";
  import type { RelayPurpose } from "../../lib/relay-command";
  import type { ConnectionMode } from "../../state/types";
  import RelayPane from "./RelayPane.svelte";
  import TailscalePane from "./TailscalePane.svelte";

  let {
    tabs,
    mode = $bindable("wisp"),
    relay = $bindable(""),
    use,
    purpose,
    disabled = false,
    onchange = async () => {},
    onscanned,
  }: {
    tabs: ConnectionMode[];
    mode?: ConnectionMode;
    /** The Wisp relay: its WebRTC link, or a wss:// address. */
    relay?: string;
    use: "settings" | "pair";
    /** What a relay run from the Wisp tab's helper does, to start with. */
    purpose: RelayPurpose;
    disabled?: boolean;
    onchange?: () => Promise<void>;
    onscanned?: (text: string) => void;
  } = $props();

  const labels: Record<ConnectionMode, "conn.mode.tailscale" | "conn.mode.wisp"> = {
    tailscale: "conn.mode.tailscale",
    wisp: "conn.mode.wisp",
  };
  const shown = $derived(tabs.includes(mode) ? mode : tabs[0]);
</script>

{#if tabs.length > 1}
  <fieldset class="segmented">
    <legend class="visually-hidden">{t("conn.mode")}</legend>
    {#each tabs as m (m)}
      <label>
        <input type="radio" name={`conn-mode-${use}`} value={m} bind:group={mode} {disabled} onchange={() => onchange()} />
        <span>{t(labels[m])}</span>
      </label>
    {/each}
  </fieldset>
{/if}

{#if shown === "tailscale"}
  <TailscalePane {onchange} />
{:else}
  <RelayPane bind:value={relay} {use} {purpose} {disabled} onchange={() => void onchange()} {onscanned} />
{/if}
