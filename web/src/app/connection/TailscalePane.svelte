<script lang="ts">
  // The Tailscale tab of the connection panel: tailscale-web in the page
  // (Mode A): control server, logging in, the exit node.
  import { engine, errorText } from "../../engine-client";
  import type { TailscaleStatus } from "../../engine-client/protocol";
  import { t } from "../../lib/i18n";
  import { app } from "../../state/app-state.svelte";
  import { connectTailscale, disconnectTailscale, nodeLabel } from "../actions";

  let { onchange }: { onchange: () => Promise<void> } = $props();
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
    void refreshStatus();
  });

  async function refreshStatus() {
    try {
      status = await engine.call("tailscaleStatus", {});
    } catch {
      // Not started yet.
    }
  }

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
    await onchange();
    try {
      status = await engine.call("tailscaleSetExitNode", { id });
    } catch (e) {
      failure = errorText(e);
    }
  }
</script>

{#if c}
  <p class="muted">{t("conn.tailscaleIntro")}</p>
  <label>
    <span>{t("conn.controlUrl")}</span>
    <input
      type="url"
      bind:value={c.tailscale.controlUrl}
      placeholder="https://controlplane.tailscale.com"
      disabled={active || starting}
      onchange={onchange}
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
  {#if failure}<p class="bad">{failure}</p>{/if}
{/if}

<style>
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

  .ok {
    color: var(--success);
  }

  .bad {
    color: var(--danger);
  }
</style>
