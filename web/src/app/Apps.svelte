<script lang="ts">
  // Installed apps on the current device, their expiry, and refresh.
  import { errorText } from "../engine-client";
  import type { EntitlementChoices, ProgressEvent } from "../engine-client/protocol";
  import ProgressView from "../lib/ProgressView.svelte";
  import { cleanChoices, recordAppIds, sameChoices } from "../lib/entitlement-plan";
  import { t } from "../lib/i18n";
  import { href } from "../lib/routes";
  import { app } from "../state/app-state.svelte";
  import type { AppRecord } from "../state/types";
  import {
    appleAccount,
    appleForDevice,
    connectionReady,
    currentDevice,
    daysLeft,
    forgetApp,
    hasKeptIpa,
    refreshApp,
    reinstallApp,
  } from "./actions";
  import Entitlements from "./Entitlements.svelte";
  import FoundApps from "./FoundApps.svelte";
  import InstalledEntitlements from "./InstalledEntitlements.svelte";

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

  /** Apps whose entitlement list is open, and the choices being made there. */
  let entOpen = $state<Record<string, boolean>>({});
  let drafts = $state<Record<string, Record<string, EntitlementChoices>>>({});

  function toggleEntitlements(a: AppRecord) {
    if (!entOpen[a.bundleId]) drafts[a.bundleId] = JSON.parse(JSON.stringify(a.entitlementChoices ?? {}));
    entOpen[a.bundleId] = !entOpen[a.bundleId];
  }

  function freeTeam(a: AppRecord): boolean {
    return (a.appleId ? appleAccount(a.appleId) : appleForDevice(device))?.freeAccount ?? true;
  }

  function lastResults(a: AppRecord) {
    return Object.fromEntries((a.capabilities ?? []).map((c) => [c.name, c]));
  }

  async function applyEntitlements(a: AppRecord, ev?: Event) {
    const input = ev?.currentTarget as HTMLInputElement | undefined;
    const picked = input?.files?.[0];
    if (input && !picked) return;
    const key = a.bundleId;
    const ids = recordAppIds(a) ?? [];
    busy = key;
    progress = null;
    try {
      let storeError: string | null = null;
      const r = await reinstallApp(a, cleanChoices(drafts[key], ids), (e) => (progress = e), picked, (e) => (storeError = errorText(e)));
      drafts[r.bundleId] = JSON.parse(JSON.stringify(r.entitlementChoices ?? {}));
      messages[r.bundleId] = {
        ok: true,
        text: storeError ? `${t("apps.entApplied")} ${t("install.storeFailed", { error: storeError })}` : t("apps.entApplied"),
      };
    } catch (e) {
      messages[key] = { ok: false, text: errorText(e) };
    } finally {
      busy = null;
      progress = null;
      if (input) input.value = "";
    }
  }

  async function forget(a: AppRecord) {
    if (!s || !confirm(t("apps.forgetConfirm", { name: a.name }))) return;
    await forgetApp(a);
  }

  const megabytes = (n: number) => `${(n / 1e6).toFixed(1)} MB`;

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
            {#if a.keptIpa && a.origin.kind === "file"}<span class="muted">{t("apps.keptIpa", { size: megabytes(a.keptIpa.size) })}</span>{/if}
            {#if a.storedIpa && a.origin.kind === "file"}<span class="muted">{t("apps.storedIpa", { name: a.storedIpa.name })}</span>{/if}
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
              <button
                class="button secondary small"
                type="button"
                aria-expanded={!!entOpen[a.bundleId]}
                onclick={() => toggleEntitlements(a)}
              >
                {t("apps.entitlements")}
              </button>
            {/if}
            <button class="button secondary small" type="button" disabled={busy !== null} onclick={() => forget(a)}>
              {t("apps.forget")}
            </button>
          </div>
          {#if entOpen[a.bundleId] && !a.asIs}
            {@const ids = recordAppIds(a)}
            <div class="ent-panel">
              {#if !ids}
                <p class="muted small">{a.origin.kind === "device" ? t("apps.entFound") : t("apps.entUnknown")}</p>
                <InstalledEntitlements app={a} {ready} disabled={busy !== null} only />
              {:else}
                <Entitlements
                  {ids}
                  freeTeam={freeTeam(a)}
                  keepIds={!!a.keepsBundleIds}
                  mainBundleId={a.originalBundleId}
                  paths={(a.bundleEntitlements ?? []).map((b) => b.path)}
                  bind:choices={drafts[a.bundleId]}
                  disabled={busy !== null}
                  results={lastResults(a)}
                />
                {#if !sameChoices(drafts[a.bundleId], a.entitlementChoices, ids)}
                  <p class="muted small">{t("apps.entApplyHint")}</p>
                  <div class="actions">
                    {#if !hasKeptIpa(a)}
                      <label class="button small file-button" class:disabled={!ready || busy !== null}>
                        {t("apps.entApplyFile")}
                        <input
                          type="file"
                          accept=".ipa,application/octet-stream"
                          disabled={!ready || busy !== null}
                          onchange={(e) => applyEntitlements(a, e)}
                        />
                      </label>
                    {:else}
                      <button class="button small" type="button" disabled={!ready || busy !== null} onclick={() => applyEntitlements(a)}>
                        {t("apps.entApply")}
                      </button>
                    {/if}
                    <button
                      class="button secondary small"
                      type="button"
                      disabled={busy !== null}
                      onclick={() => (drafts[a.bundleId] = JSON.parse(JSON.stringify(a.entitlementChoices ?? {})))}
                    >
                      {t("apps.entReset")}
                    </button>
                  </div>
                {/if}
                <InstalledEntitlements app={a} {ready} disabled={busy !== null} />
              {/if}
            </div>
          {/if}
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

  .ent-panel {
    grid-column: 1 / -1;
    display: grid;
    gap: 10px;
    padding-top: 4px;
    border-top: 1px solid var(--separator);
  }

  .ent-panel p {
    margin: 0;
  }

  .small {
    font-size: 0.85rem;
  }

  .file-button {
    display: inline-flex;
    align-items: center;
    position: relative;
    overflow: hidden;
    cursor: pointer;
  }

  .file-button input {
    position: absolute;
    inset: 0;
    opacity: 0;
    cursor: pointer;
  }

  .file-button.disabled {
    opacity: 0.5;
    pointer-events: none;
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
