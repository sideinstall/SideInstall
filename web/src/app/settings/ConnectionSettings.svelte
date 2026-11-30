<script lang="ts">
  // Settings › Connection: how the page reaches the iPhone and Apple.
  // Mode A: tailscale-web; Mode B: a Wisp relay; dev: the local relay.
  import { engine, errorText } from "../../engine-client";
  import type { TailscaleStatus } from "../../engine-client/protocol";
  import { t, type I18nKey } from "../../lib/i18n";
  import { app, saveState } from "../../state/app-state.svelte";
  import type { ConnectionMode } from "../../state/types";
  import { applyConnection } from "../actions";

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

  async function startTailscale() {
    starting = true;
    failure = null;
    try {
      await changed();
      status = await engine.call("tailscaleStart", {});
    } catch (e) {
      failure = errorText(e);
    } finally {
      starting = false;
    }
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
        <input type="url" bind:value={c.tailscale.controlUrl} placeholder="https://controlplane.tailscale.com" onchange={changed} />
      </label>
      <button class="button" type="button" disabled={starting} onclick={startTailscale}>
        {status && status.phase !== "idle" ? t("conn.tailscaleRefresh") : t("conn.tailscaleStart")}
      </button>
      {#if status && status.phase !== "idle"}
        <p class="muted">{t("conn.tailscalePhase", { phase: status.phase })}{status.derpRegion ? ` · DERP ${status.derpRegion}` : ""}</p>
      {/if}
      {#if (loginUrl || status?.loginUrl) && status?.phase === "needs-login"}
        <p><a class="button secondary" href={loginUrl ?? status?.loginUrl} target="_blank" rel="noopener">{t("conn.tailscaleLogin")}</a></p>
      {/if}
      {#if status?.ipv4}
        <p class="ok">{t("conn.tailscaleUp", { ip: status.ipv4 })}</p>
      {/if}
      {#if status?.error}<p class="bad">{status.error}</p>{/if}
      {#if status?.exitNodes?.length}
        <label>
          <span>{t("conn.exitNode")}</span>
          <select value={c.tailscale.exitNode} onchange={(e) => setExitNode((e.currentTarget as HTMLSelectElement).value)}>
            <option value="">{t("conn.exitNodeNone")}</option>
            {#each status.exitNodes as n (n.id)}
              <option value={n.id}>{n.hostName} ({n.tailscaleIP}){n.online ? "" : ` (${t("conn.offline")})`}</option>
            {/each}
          </select>
          <small class="muted">{t("conn.exitNodeHint")}</small>
        </label>
      {/if}
    {:else if c.mode === "wisp"}
      <label>
        <span>{t("conn.wispUrl")}</span>
        <input type="url" bind:value={c.wispUrl} placeholder="wss://relay.example.ts.net/wisp/" onchange={changed} />
        <small class="muted">{t("conn.wispHint")}</small>
      </label>
    {:else}
      <label>
        <span>{t("conn.devUrl")}</span>
        <input type="url" bind:value={c.devUrl} placeholder={`ws://${location.hostname}:8790/wisp/`} onchange={changed} />
        <small class="muted">{t("conn.devHint")}</small>
      </label>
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

  .segmented {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: 1fr;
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
