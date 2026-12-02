<script lang="ts">
  // Settings › Connection: how the page reaches the iPhone and Apple.
  // Mode A: tailscale-web; Mode B: a Wisp relay; dev: the local relay.
  import { engine, errorText } from "../../engine-client";
  import type { RelayStatus, TailscaleStatus } from "../../engine-client/protocol";
  import { t, type I18nKey } from "../../lib/i18n";
  import { app, saveState } from "../../state/app-state.svelte";
  import type { ConnectionMode } from "../../state/types";
  import { applyConnection, connectTailscale, disconnectTailscale, nodeLabel } from "../actions";
  import { parseRelayLink } from "../../lib/relay-rtc";

  const modes: ConnectionMode[] = ["tailscale", "wisp", "dev"];
  const c = $derived(app.state?.connection);

  let status = $state<TailscaleStatus | null>(null);
  let loginUrl = $state<string | null>(null);
  let failure = $state<string | null>(null);
  let starting = $state(false);

  // Node state is saved by App.svelte; here only what the page shows.
  $effect(() =>
    engine.onTailscale((e) => {
      if (e.loginUrl) loginUrl = e.loginUrl;
      if (e.state) {
        status = { ...(status ?? { exitNodes: [] }), ...e.state } as TailscaleStatus;
        if (e.state.phase === "running") void refreshStatus();
      }
    }),
  );

  $effect(() => {
    if (c?.mode === "tailscale") void refreshStatus();
  });

  async function refreshStatus() {
    try {
      status = await engine.call("tailscaleStatus", {});
    } catch {
      // Not started yet.
    }
  }

  async function changed() {
    await saveState();
    await applyConnection();
  }

  // What the Wisp relay says about itself (its STATUS, over the connection).
  let relayStatus = $state<RelayStatus | null>(null);
  $effect(() => {
    const url = c?.mode === "wisp" ? c.wispUrl : c?.mode === "dev" ? c.devUrl : "";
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

  // Opened from a relay's QR code (WISPProxy --rtc): its link becomes the
  // Wisp relay. The link holds the relay's password, so it leaves the
  // address bar.
  const openedLink = parseRelayLink(location.hash) ? location.href : null;
  if (openedLink) history.replaceState(null, "", "#/settings");
  $effect(() => {
    const conn = app.state?.connection;
    if (!openedLink || !conn || conn.wispUrl === openedLink) return;
    conn.mode = "wisp";
    conn.wispUrl = openedLink;
    void changed();
  });

  const active = $derived(
    !!status && (status.phase === "loading" || status.phase === "starting" || status.phase === "needs-login" || status.phase === "running"),
  );
  // The step the one main button is on: Connect → (Connecting) → Log in → Go to Add Device; Retry after a failure.
  const phase = $derived(failure && !active ? "error" : (status?.phase ?? "idle"));
  const loginHref = $derived(loginUrl ?? status?.loginUrl ?? null);

  async function startTailscale() {
    starting = true;
    failure = null;
    try {
      status = await connectTailscale();
    } catch (e) {
      if (!(e instanceof Error && (e as { code?: string }).code === "restarted")) failure = errorText(e);
    } finally {
      starting = false;
    }
  }

  /** Starts over in a fresh Worker: a failed tailscale-web start may leave Go in a bad state. */
  async function retry() {
    failure = null;
    loginUrl = null;
    status = { phase: "idle", exitNodes: [], peers: [] };
    engine.restart();
    await startTailscale();
  }

  async function disconnect() {
    failure = null;
    loginUrl = null;
    status = { phase: "idle", exitNodes: [], peers: [] };
    await disconnectTailscale();
  }

  async function setExitNode(id: string) {
    if (!c) return;
    c.tailscale.exitNode = id;
    await changed();
    try {
      status = await engine.call("tailscaleSetExitNode", { id });
    } catch (e) {
      failure = errorText(e);
    }
  }
</script>

{#if c}
  <section class="card">
    <h2>{t("conn.title")}</h2>
    <p class="muted">{t("conn.intro")}</p>
    <fieldset class="segmented">
      <legend class="visually-hidden">{t("conn.mode")}</legend>
      {#each modes as m (m)}
        <label>
          <input type="radio" name="conn-mode" value={m} bind:group={c.mode} onchange={changed} />
          <span>{t(`conn.mode.${m}` as I18nKey)}</span>
        </label>
      {/each}
    </fieldset>

    {#if c.mode === "tailscale"}
      <p class="muted">{t("conn.tailscaleIntro")}</p>
      <label>
        <span>{t("conn.controlUrl")}</span>
        <input
          type="url"
          bind:value={c.tailscale.controlUrl}
          placeholder="https://controlplane.tailscale.com"
          disabled={active || starting}
          onchange={changed}
        />
      </label>
      {#if phase === "running" && status?.exitNodes?.length}
        <label>
          <span>{t("conn.exitNode")}</span>
          <select value={c.tailscale.exitNode} onchange={(e) => setExitNode((e.currentTarget as HTMLSelectElement).value)}>
            <option value="">{t("conn.exitNodeNone")}</option>
            {#each status.exitNodes as n (n.id)}
              <option value={n.id}>{nodeLabel(n)} ({n.tailscaleIP}){n.online ? "" : ` (${t("conn.offline")})`}</option>
            {/each}
          </select>
          <small class="muted">{t("conn.exitNodeHint")}</small>
        </label>
      {/if}
      <!-- One button that walks through the steps; each tap does one thing. -->
      {#if phase === "needs-login" && loginHref}
        <a class="button" href={loginHref} target="_blank" rel="noopener">{t("conn.tailscaleLogin")}</a>
      {:else if phase === "running"}
        <a class="button" href="#/devices?add">{t("conn.tailscaleNext")}</a>
      {:else if phase === "error"}
        <button class="button" type="button" onclick={retry}>{t("conn.tailscaleRetry")}</button>
      {:else if active || starting}
        <button class="button" type="button" disabled>{t("conn.tailscaleConnecting")}</button>
      {:else}
        <button class="button" type="button" onclick={startTailscale}>{t("conn.tailscaleStart")}</button>
      {/if}
      {#if phase === "needs-login" && loginHref}
        <small class="muted">{t("conn.tailscaleLoginHint")}</small>
      {/if}
      {#if phase !== "idle"}
        <p class="muted">{t("conn.tailscalePhase", { phase })}{status?.derpRegion ? ` · DERP ${status.derpRegion}` : ""}</p>
      {/if}
      {#if phase === "running" && status?.ipv4}
        <p class="ok">{t("conn.tailscaleUp", { ip: status.ipv4 })}</p>
      {/if}
      {#if status?.error && !failure}<p class="bad">{status.error}</p>{/if}
      {#if active}
        <div class="actions">
          <button class="button secondary small" type="button" onclick={disconnect}>{t("conn.tailscaleStop")}</button>
          {#if phase === "running"}
            <button class="button secondary small" type="button" onclick={refreshStatus}>{t("conn.tailscaleRefresh")}</button>
          {/if}
        </div>
      {/if}
    {:else if c.mode === "wisp"}
      <label>
        <span>{t("conn.wispUrl")}</span>
        <input type="url" bind:value={c.wispUrl} placeholder="wss://relay.example.ts.net/wisp/" onchange={changed} />
        <small class="muted">{t("conn.wispHint")}</small>
        {#if parseRelayLink(c.wispUrl)?.pairing}
          <p class="warn">{t("conn.wispPairingOnly")}</p>
        {:else if parseRelayLink(c.wispUrl)}
          <small class="muted">{t("conn.wispRtc")}</small>
        {/if}
      </label>
    {:else}
      <label>
        <span>{t("conn.devUrl")}</span>
        <input type="url" bind:value={c.devUrl} placeholder={`ws://${location.hostname}:8790/wisp/`} onchange={changed} />
        <small class="muted">{t("conn.devHint")}</small>
      </label>
    {/if}
    {#if (c.mode === "wisp" || c.mode === "dev") && relayStatus}
      <small class="muted">{t("conn.relayStatus", { name: relayStatus.name ?? "relay", version: relayStatus.version ?? "?" })}</small>
      {#if relayStatus.profile === "pairing"}<p class="warn">{t("conn.wispPairingOnly")}</p>{/if}
      {#if relayStatus.exit?.kind === "tailscale" && relayStatus.exit.online === false}
        <p class="warn">{t("conn.relayExitOffline", { node: relayStatus.exit.node ?? "?" })}</p>
      {/if}
    {/if}
    {#if failure}<p class="bad">{failure}</p>{/if}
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

  label {
    display: grid;
    gap: 6px;
  }

  label > span {
    font-weight: 600;
    font-size: 0.9rem;
  }

  input[type="url"],
  select {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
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

  .segmented {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(0, auto);
    margin: 0;
    padding: 2px;
    border: 0;
    border-radius: 9px;
    background: var(--segment-track);
  }

  .segmented label {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    min-height: var(--tap);
    border-radius: 7px;
    font-size: 0.9rem;
    text-align: center;
  }

  .segmented input {
    position: absolute;
    inset: 0;
    opacity: 0;
    margin: 0;
  }

  .segmented label:has(input:checked) {
    background: var(--segment-thumb);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.12);
    font-weight: 600;
  }

  .segmented label:has(input:focus-visible) {
    outline: 3px solid color-mix(in srgb, var(--accent) 60%, transparent);
  }

  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }

  .ok {
    color: var(--success);
  }

  .bad {
    color: var(--danger);
  }
</style>
