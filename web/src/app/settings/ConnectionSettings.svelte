<script lang="ts">
  // Settings › Connection: how the page reaches the iPhone and Apple
  // (connection/ConnectionPanel): Tailscale in the page (Mode A), or a Wisp
  // relay (Mode B; in development, wispproxy --dev at ws://…:8790/wisp/).
  import { engine } from "../../engine-client";
  import type { RelayStatus } from "../../engine-client/protocol";
  import { t } from "../../lib/i18n";
  import { linkTurnsStorageOn } from "../../lib/ipa-storage";
  import { parseRelayLink } from "../../lib/relay-rtc";
  import { app, saveState } from "../../state/app-state.svelte";
  import { applyConnection } from "../actions";
  import ConnectionPanel from "../connection/ConnectionPanel.svelte";

  const c = $derived(app.state?.connection);

  async function changed() {
    await saveState();
    await applyConnection();
  }

  // What the Wisp relay says about itself (its STATUS, over the connection).
  let relayStatus = $state<RelayStatus | null>(null);
  $effect(() => {
    const url = c?.mode === "wisp" ? c.wispUrl : "";
    relayStatus = null;
    if (!url || parseRelayLink(url)?.pairing) return;
    let live = true;
    void engine
      .call("relayStatus", {})
      .then((st) => {
        if (live) relayStatus = st;
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  });

  // Opened from a relay's QR code (wispproxy's WebRTC entry): its link
  // becomes the Wisp relay. The link holds the relay's password, so it
  // leaves the address bar.
  const openedLink = parseRelayLink(location.hash) ? location.href : null;
  if (openedLink) history.replaceState(null, "", "#/settings");
  $effect(() => {
    const conn = app.state?.connection;
    if (!openedLink || !conn || conn.wispUrl === openedLink) return;
    conn.mode = "wisp";
    conn.wispUrl = openedLink;
    // A relay that keeps IPAs (store=relay): the page keeps them there.
    if (linkTurnsStorageOn(openedLink) && app.state) app.state.storage = { kind: "relay" };
    void changed();
  });
</script>

{#if c}
  <section class="card">
    <h2>{t("conn.title")}</h2>
    <p class="muted">{t("conn.intro")}</p>
    <ConnectionPanel tabs={["tailscale", "wisp"]} bind:mode={c.mode} bind:relay={c.wispUrl} use="settings" purpose="sign" onchange={changed} />
    {#if c.mode === "wisp" && relayStatus}
      <small class="muted">{t("conn.relayStatus", { name: relayStatus.name ?? "relay", version: relayStatus.version ?? "?" })}</small>
      {#if relayStatus.outbound === "pair"}<p class="warn">{t("conn.wispPairingOnly")}</p>{/if}
      {#if relayStatus.exit?.kind === "tailscale" && relayStatus.exit.online === false}
        <p class="warn">{t("conn.relayExitOffline", { node: relayStatus.exit.node ?? "?" })}</p>
      {/if}
    {/if}
  </section>
{/if}

<style>
  section {
    display: grid;
    gap: 12px;
  }

  h2,
  p {
    margin: 0;
  }

  small {
    font-size: 0.82rem;
  }

  .warn {
    color: var(--warning);
  }
</style>
