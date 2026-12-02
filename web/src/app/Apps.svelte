<script lang="ts">
  // Installed apps on the current device, their expiry, and refresh.
  import { errorText } from "../engine-client";
  import type { ProgressEvent } from "../engine-client/protocol";
  import ProgressView from "../lib/ProgressView.svelte";
  import { t } from "../lib/i18n";
  import { href } from "../lib/routes";
  import { app, saveState } from "../state/app-state.svelte";
  import type { AppRecord } from "../state/types";
  import { connectionReady, currentDevice, daysLeft, refreshApp } from "./actions";
  import FoundApps from "./FoundApps.svelte";

  const s = $derived(app.state);
  const device = $derived(s ? currentDevice() : null);
  const apps = $derived(
    s && device ? s.apps.filter((a) => a.deviceId === device.id).sort((a, b) => a.expires.localeCompare(b.expires)) : [],
  );
  const setup = $derived(
    s ? { connection: connectionReady(), device: !!device, apple: s.appleAccounts.length > 0 } : { connection: false, device: false, apple: false },
  );
  const ready = $derived(setup.connection && setup.device && setup.apple);

  let busy = $state<string | null>(null);
  let progress = $state<ProgressEvent | null>(null);
  let messages = $state<Record<string, { ok: boolean; text: string }>>({});

  async function refresh(a: AppRecord) {
    busy = a.bundleId;
    progress = null;
    try {
      const outcome = await refreshApp(a, (e) => (progress = e));
      messages[a.bundleId] = { ok: true, text: outcome === "reinstalled" ? t("apps.reinstalled") : t("apps.refreshed") };
    } catch (e) {
      messages[a.bundleId] = { ok: false, text: errorText(e) };
    } finally {
      busy = null;
      progress = null;
    }
  }

  async function refreshAll() {
    // Apps installed as they were can't be refreshed here.
    for (const a of apps.filter((x) => !x.asIs)) {
      await refresh(a);
    }
  }

  async function forget(a: AppRecord) {
    if (!s || !confirm(t("apps.forgetConfirm", { name: a.name }))) return;
    s.apps = s.apps.filter((x) => x !== a);
    await saveState();
  }

  function expiryText(iso: string): string {
    const d = daysLeft(iso);
    if (d < 0) return t("apps.expired");
    if (d === 0) return t("apps.expiresToday");
    return t("apps.expiresIn", { n: d });
  }
</script>

<div class="page-apps">
  {#if !ready}
    <section class="card setup">
      <h2>{t("setup.title")}</h2>
      <ol>
        <li class:done={setup.connection}>
          <a href={href("settings")}>{t("setup.connection")}</a>
        </li>
        <li class:done={setup.device}>
          <a href={href("devices")}>{t("setup.device")}</a>
        </li>
        <li class:done={setup.apple}>
          <a href={`${href("devices")}?apple`}>{t("setup.apple")}</a>
        </li>
      </ol>
    </section>
  {/if}

  {#if device}
    <div class="head">
      <p class="muted">{t("apps.on", { name: device.name })}</p>
      {#if apps.length}
        <button class="button secondary small" type="button" disabled={!ready || busy !== null} onclick={refreshAll}>
          {t("apps.refreshAll")}
        </button>
      {/if}
    </div>
  {/if}

  {#if apps.length === 0}
    <section class="card empty">
      <p>{t("apps.none")}</p>
      <a class="button" href={href("install")}>{t("apps.installFirst")}</a>
    </section>
  {:else}
    <ul class="list">
      {#each apps as a (a.bundleId)}
        <li class="card item">
          {#if a.icon}
            <img class="icon" src={a.icon} alt="" width="56" height="56" />
          {:else}
            <div class="icon placeholder" aria-hidden="true"></div>
          {/if}
          <div class="meta">
            <strong>{a.name}</strong>
            <span class="muted">{a.version} · {a.bundleId}</span>
            {#if a.origin.kind === "device"}<span class="muted">{t("apps.foundNote")}</span>{/if}
            {#if a.asIs}<span class="muted">{t("apps.asIs")}</span>{/if}
            <span class:warn={daysLeft(a.expires) <= 2} class:bad={daysLeft(a.expires) < 0}>{expiryText(a.expires)}</span>
            {#if busy === a.bundleId}
              <ProgressView event={progress} />
            {:else if messages[a.bundleId]}
              <span class:ok={messages[a.bundleId].ok} class:bad={!messages[a.bundleId].ok}>{messages[a.bundleId].text}</span>
            {/if}
          </div>
          <div class="actions">
            {#if !a.asIs}
              <button class="button small" type="button" disabled={!ready || busy !== null} onclick={() => refresh(a)}>
                {t("apps.refresh")}
              </button>
            {/if}
            <button class="button secondary small" type="button" disabled={busy !== null} onclick={() => forget(a)}>
              {t("apps.forget")}
            </button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}

  {#if device && setup.apple}
    <FoundApps {device} disabled={busy !== null} />
  {/if}
</div>

<style>
  .page-apps {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  h2,
  p {
    margin: 0;
  }

  .setup {
    display: grid;
    gap: 10px;
  }

  .setup ol {
    margin: 0;
    padding-left: 22px;
    display: grid;
    gap: 6px;
  }

  .setup li.done {
    color: var(--text-2);
    text-decoration: line-through;
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin: 0 4px;
  }

  .empty {
    display: grid;
    gap: 12px;
    justify-items: start;
  }

  .empty a.button,
  .setup a {
    text-decoration: none;
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 12px;
  }

  .item {
    display: grid;
    grid-template-columns: 56px minmax(0, 1fr);
    gap: 12px;
    align-items: start;
  }

  .icon {
    width: 56px;
    height: 56px;
    border-radius: 13px;
  }

  .placeholder {
    background: var(--separator);
  }

  .meta {
    display: grid;
    gap: 2px;
    min-width: 0;
  }

  .meta span {
    font-size: 0.88rem;
    overflow-wrap: anywhere;
  }

  .actions {
    grid-column: 1 / -1;
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  @media (min-width: 600px) {
    .item {
      grid-template-columns: 56px minmax(0, 1fr) auto;
      align-items: center;
    }

    .actions {
      grid-column: auto;
    }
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

  .warn {
    color: var(--warning);
  }
</style>
