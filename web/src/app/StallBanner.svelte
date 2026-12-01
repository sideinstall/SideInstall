<script lang="ts">
  // Shown when an operation has gone quiet for a while (a dropped Tailscale
  // or relay connection leaves it waiting): says so and offers Cancel, which
  // fails every network connection, or restarts the engine if that isn't
  // enough. Before this, the only way out was reloading the page.
  import { engine } from "../engine-client";
  import type { TailscaleState } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import { app } from "../state/app-state.svelte";
  import { applyConnection } from "./actions";

  /** Seconds without progress before offering Cancel. */
  const QUIET_S = 20;

  let stuck = $state<{ method: string; seconds: number } | null>(null);
  let tailscale = $state<TailscaleState | null>(null);
  let cancelling = $state(false);
  let note = $state<string | null>(null);

  $effect(() => {
    const timer = setInterval(() => (stuck = engine.stalled()), 1000);
    return () => clearInterval(timer);
  });
  $effect(() =>
    engine.onTailscale((e) => {
      if (e.state) tailscale = e.state;
    }),
  );

  const tailscaleDown = $derived(
    app.state?.connection.mode === "tailscale" && !!tailscale && tailscale.phase !== "running" && tailscale.phase !== "idle",
  );

  async function cancel() {
    cancelling = true;
    try {
      const how = await engine.cancelStuck();
      if (how === "restarted") {
        await applyConnection().catch(() => {});
        note = t("stall.restarted");
      } else {
        note = t("stall.cancelled");
      }
      setTimeout(() => (note = null), 6000);
    } finally {
      cancelling = false;
    }
  }
</script>

{#if stuck && stuck.seconds >= QUIET_S}
  <div class="card stall" role="status" aria-live="polite">
    <p>{t("stall.text", { s: stuck.seconds })}</p>
    <p class="muted">{tailscaleDown ? t("stall.tailscaleDown") : t("stall.hint")}</p>
    <button class="button" type="button" disabled={cancelling} onclick={cancel}>{t("stall.cancel")}</button>
  </div>
{:else if note}
  <p class="muted note" aria-live="polite">{note}</p>
{/if}

<style>
  .stall {
    display: grid;
    gap: 8px;
    justify-items: start;
    margin-bottom: 16px;
    border: 1px solid var(--warning);
  }
  .stall p {
    margin: 0;
  }
  .note {
    margin: 0 4px 12px;
  }
</style>
