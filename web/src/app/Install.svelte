<script lang="ts">
  // Install an IPA from a file, a URL, or a source (#/install?url=…&source=…&bundle=…).
  import { untrack } from "svelte";
  import { EngineCallError, errorText } from "../engine-client";
  import type { AppleCertificate, EntitlementChoices, IpaInfo, ProgressEvent } from "../engine-client/protocol";
  import ProgressView from "../lib/ProgressView.svelte";
  import type { DavEntry } from "../lib/ipa-storage";
  import { cleanChoices, plannedAppIds, type ExtensionMode } from "../lib/entitlement-plan";
  import { t, type I18nKey } from "../lib/i18n";
  import { asIsCheck, keepIdsReason } from "../lib/own-build";
  import { href } from "../lib/routes";
  import { app } from "../state/app-state.svelte";
  import type { AppRecord, IpaOrigin } from "../state/types";
  import {
    appleForDevice,
    connectionReady,
    currentDevice,
    deleteStoredIpa,
    downloadIpa,
    inspectIpa,
    installAsIs,
    installIpa,
    listStoredIpas,
    previousInstall,
    readStoredIpa,
    storageOn,
    teamAppIds,
  } from "./actions";
  import Entitlements from "./Entitlements.svelte";

  /** Above this, warn: Safari on iPhone may run out of memory signing it in one piece. */
  const LARGE = 300 * 1024 * 1024;

  const params = new URLSearchParams(location.hash.split("?")[1] ?? "");
  let url = $state(params.get("url") ?? "");
  const fromSource = params.get("source");
  const sourceBundle = params.get("bundle");

  let bytes: Uint8Array | null = null;
  /** The picked file (a file install): kept in this browser once installed. */
  let picked: File | null = null;
  let origin = $state<IpaOrigin | null>(null);
  let info = $state<IpaInfo | null>(null);
  let size = $state(0);
  /** Extensions: an App ID each, the main app's profile, or left out. */
  let extensionMode = $state<ExtensionMode>("own");
  let displayName = $state("");
  /** Entitlements to leave out or add, by App ID bundle path. */
  let choices = $state<Record<string, EntitlementChoices>>({});
  /** Keep the IPA's own identifiers (offered for the team's own build). */
  let keepIds = $state(false);
  /** Install it unchanged (offered when its own profile allows this iPhone). */
  let asIs = $state(false);
  /** The team's App ID identifiers; null until Apple answers (or when it can't). */
  let teamIds = $state<ReadonlySet<string> | null>(null);
  let teamIdsLookup: Promise<unknown> | null = null;
  let busy = $state(false);
  let progress = $state<ProgressEvent | null>(null);
  let failure = $state<string | null>(null);
  let done = $state<AppRecord | null>(null);
  let certChoice = $state<AppleCertificate[] | null>(null);
  /** The IPA came from the IPA storage: the record points at it, nothing is saved again. */
  let fromStorage = $state<{ name: string; size: number } | null>(null);
  /** What became of saving the picked file to the IPA storage. */
  let storeNote = $state<{ ok: boolean; text: string } | null>(null);

  /** The IPAs in the IPA storage (lib/ipa-storage.ts); null until read. */
  let library = $state<DavEntry[] | null>(null);
  let libraryBusy = $state(false);
  let libraryError = $state<string | null>(null);

  async function loadLibrary() {
    libraryBusy = true;
    libraryError = null;
    try {
      library = await listStoredIpas();
    } catch (e) {
      libraryError = errorText(e);
    } finally {
      libraryBusy = false;
    }
  }

  // Read once when the page opens, if there is a storage and a connection.
  if (app.state && storageOn() && connectionReady()) void loadLibrary();

  /** Its size, and the day it was saved. */
  function entryMeta(entry: DavEntry): string {
    const size = entry.size >= 1e6 ? `${(entry.size / 1e6).toFixed(1)} MB` : `${Math.max(1, Math.round(entry.size / 1e3))} KB`;
    const when = entry.modified ? Date.parse(entry.modified) : NaN;
    return Number.isNaN(when) ? size : `${size} · ${new Date(when).toLocaleDateString()}`;
  }

  async function useStored(entry: DavEntry) {
    busy = true;
    progress = null;
    failure = null;
    try {
      const b = await readStoredIpa(entry.name, (e) => (progress = e));
      picked = null;
      await load(b, { kind: "file", fileName: entry.name });
      fromStorage = { name: entry.name, size: b.length };
    } catch (e) {
      failure = errorText(e);
    } finally {
      busy = false;
      progress = null;
    }
  }

  async function deleteStored(entry: DavEntry) {
    if (!confirm(t("install.library.deleteConfirm", { name: entry.name }))) return;
    libraryBusy = true;
    try {
      await deleteStoredIpa(entry.name);
      if (fromStorage?.name === entry.name) fromStorage = null;
      library = await listStoredIpas();
    } catch (e) {
      libraryError = errorText(e);
    } finally {
      libraryBusy = false;
    }
  }

  const s = $derived(app.state);
  const device = $derived(s ? currentDevice() : null);
  const apple = $derived(s ? appleForDevice(device) : null);
  const ready = $derived(!!s && connectionReady() && !!device && !!apple);
  const extensions = $derived(info ? info.bundles.filter((b) => b.kind === "app_extension") : []);
  // A developer's own build (lib/own-build.ts): installed as it is, or signed
  // again keeping its identifiers. Both are only offered when they apply.
  const asIsState = $derived(info && device ? asIsCheck(info, device.udid) : null);
  const asIsOn = $derived(asIs && !!asIsState?.ok);
  const asIsReady = $derived(!!s && connectionReady() && !!device);
  const keepReason = $derived(info && apple ? keepIdsReason(info, apple.teamId, teamIds) : null);
  const keepOn = $derived(keepIds && !!keepReason);
  // The App IDs the install makes, as the options above decide, each with
  // its entitlements to choose.
  const previous = $derived(info && device ? previousInstall(device, info, keepOn) : undefined);
  const planned = $derived(
    info
      ? plannedAppIds(info, apple?.teamId ?? "TEAMID", { keepIds: keepOn, mode: extensionMode, previous: previous?.bundleIds })
      : [],
  );
  const bundlePaths = $derived(info ? info.bundles.map((b) => b.path) : []);

  // Which App IDs the team has: asked as the page opens, so it's known by
  // the time an IPA is picked and nothing waits on it.
  $effect(() => {
    const account = apple;
    teamIds = null;
    if (!account || !connectionReady()) return;
    let live = true;
    // Only the account and the connection start a lookup: not its state,
    // which the lookup itself updates.
    const lookup = untrack(() => teamAppIds(account)).then(
      (ids) => {
        if (live) teamIds = ids;
      },
      () => {},
    );
    teamIdsLookup = lookup;
    return () => {
      live = false;
    };
  });

  async function load(b: Uint8Array, o: IpaOrigin) {
    failure = null;
    done = null;
    storeNote = null;
    fromStorage = null;
    info = null;
    bytes = b;
    size = b.length;
    origin = o;
    keepIds = false;
    asIs = false;
    try {
      info = await inspectIpa(b);
      // Installed before: start from what it was given then.
      const before = device ? previousInstall(device, info, false) : undefined;
      choices = before?.entitlementChoices ? JSON.parse(JSON.stringify(before.entitlementChoices)) : {};
      displayName = "";
    } catch (e) {
      failure = errorText(e);
      bytes = null;
    }
  }

  async function onFile(ev: Event) {
    const file = (ev.currentTarget as HTMLInputElement).files?.[0];
    if (!file) return;
    busy = true;
    try {
      picked = file;
      await load(new Uint8Array(await file.arrayBuffer()), { kind: "file", fileName: file.name });
    } finally {
      busy = false;
    }
  }

  async function fetchUrl() {
    if (!url.trim()) return;
    busy = true;
    progress = null;
    failure = null;
    try {
      const b = await downloadIpa(url.trim(), (e) => (progress = e));
      const o: IpaOrigin =
        fromSource && sourceBundle
          ? { kind: "source", sourceUrl: fromSource, appBundleId: sourceBundle, versionUrl: url.trim() }
          : { kind: "url", url: url.trim() };
      await load(b, o);
    } catch (e) {
      failure = errorText(e);
    } finally {
      busy = false;
      progress = null;
    }
  }

  async function install(revokeSerial: string | null = null) {
    if (!bytes || !origin || !info) return;
    busy = true;
    failure = null;
    certChoice = null;
    progress = null;
    // The engine takes the buffer; keep a copy in case Apple asks to revoke and we retry.
    const copy = bytes.slice();
    try {
      if (asIsOn) {
        done = await installAsIs(copy, origin, info, (e) => (progress = e));
        bytes = null;
        info = null;
        return;
      }
      // One request at a time with an Apple ID's state.
      await teamIdsLookup;
      done = await installIpa(
        copy,
        origin,
        {
          removeExtensions: extensionMode === "remove",
          shareMainProfile: extensionMode === "share",
          keepBundleIds: keepOn,
          displayName: displayName.trim() || null,
          entitlements: cleanChoices(choices, planned),
          revokeSerial,
          keepFile: origin.kind === "file" ? (picked ?? undefined) : undefined,
          storedIpa: origin.kind === "file" ? (fromStorage ?? undefined) : undefined,
          onStoreError: (e) => (storeNote = { ok: false, text: t("install.storeFailed", { error: errorText(e) }) }),
        },
        (e) => (progress = e),
      );
      if (done.storedIpa && !fromStorage) {
        storeNote = { ok: true, text: t("install.stored", { name: done.storedIpa.name }) };
        if (library) void loadLibrary();
      }
      bytes = null;
      info = null;
    } catch (e) {
      if (e instanceof EngineCallError && e.step === "certificate" && e.certificates) {
        certChoice = JSON.parse(e.certificates) as AppleCertificate[];
      }
      failure = errorText(e);
    } finally {
      busy = false;
      progress = null;
    }
  }

  if (params.get("url")) void fetchUrl();
</script>

<div class="page-install">
  {#if !ready && !(asIsOn && asIsReady)}
    <p class="card warn-card">{t("install.notReady")} <a href={href("apps")}>{t("install.seeSetup")}</a></p>
  {/if}

  <section class="card step">
    <h2>{t("install.choose")}</h2>
    <label>
      <span>{t("install.file")}</span>
      <input type="file" accept=".ipa,application/octet-stream" onchange={onFile} disabled={busy} />
    </label>
    <form class="url" onsubmit={(e) => { e.preventDefault(); fetchUrl(); }}>
      <label>
        <span>{t("install.url")}</span>
        <input type="url" bind:value={url} placeholder="https://…/App.ipa" autocomplete="off" spellcheck="false" disabled={busy} />
      </label>
      <button class="button secondary" type="submit" disabled={busy || !url.trim()}>{t("install.download")}</button>
    </form>
    {#if busy && !info}
      <ProgressView event={progress} />
    {/if}
    {#if s && storageOn()}
      <div class="library">
        <div class="library-head">
          <span class="library-title">{t("install.library.title")}</span>
          <button class="button secondary small" type="button" disabled={busy || libraryBusy || !connectionReady()} onclick={loadLibrary}>
            {t("install.library.refresh")}
          </button>
        </div>
        {#if libraryBusy && !library}
          <p class="muted small">{t("install.library.loading")}</p>
        {:else if libraryError}
          <p class="bad small">{libraryError}</p>
        {:else if library && !library.length}
          <p class="muted small">{t("install.library.empty")}</p>
        {:else if library}
          <ul class="library-list">
            {#each library as entry (entry.name)}
              <li>
                <div class="library-meta">
                  <span class="library-name">{entry.name}</span>
                  <span class="muted small">{entryMeta(entry)}</span>
                </div>
                <button class="button secondary small" type="button" disabled={busy || libraryBusy} onclick={() => useStored(entry)}>
                  {t("install.library.use")}
                </button>
                <button class="button secondary small danger" type="button" disabled={busy || libraryBusy} onclick={() => deleteStored(entry)}>
                  {t("install.library.delete")}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {/if}
  </section>

  {#if info}
    <section class="card step">
      <div class="app-head">
        {#if info.icon}<img src={info.icon} alt="" width="64" height="64" />{/if}
        <div>
          <h2>{info.name}</h2>
          <p class="muted">{info.short_version} · {info.bundles[0]?.bundle_id} · {(size / 1e6).toFixed(1)} MB</p>
          {#if info.min_os}<p class="muted">{t("install.minOs", { v: info.min_os })}</p>{/if}
        </div>
      </div>
      {#if size > LARGE}
        <p class="warn">{t("install.large")}</p>
      {/if}
      {#if asIsState?.ok}
        <div class="own">
          <label class="check">
            <input type="checkbox" bind:checked={asIs} disabled={busy} />
            <span>{t("install.asIs")}</span>
          </label>
          <p class="muted small">{t("install.asIsHint", { date: asIsState.expires ? new Date(asIsState.expires).toLocaleDateString() : "?" })}</p>
        </div>
      {:else if asIsState && (asIsState.why === "expired" || asIsState.why === "other_device")}
        <p class="muted small">{t(`install.asIsNot.${asIsState.why}`)}</p>
      {/if}
      {#if !asIsOn}
      {#if keepReason}
        <div class="own">
          <label class="check">
            <input type="checkbox" bind:checked={keepIds} disabled={busy} />
            <span>{t("install.keepIds", { id: info.bundles[0]?.bundle_id ?? "" })}</span>
          </label>
          <p class="muted small">{t(`install.keepIds.${keepReason}`)}</p>
        </div>
      {/if}
      {#if extensions.length}
        <fieldset class="choices">
          <legend>{t("install.extensions", { n: extensions.length })}</legend>
          <label class="check">
            <input type="radio" name="extensions" value="own" bind:group={extensionMode} disabled={busy} />
            <span>{t("install.extOwn", { n: extensions.length + 1 })}</span>
          </label>
          <label class="check">
            <input type="radio" name="extensions" value="share" bind:group={extensionMode} disabled={busy} />
            <span>{t("install.extShare")}</span>
          </label>
          <label class="check">
            <input type="radio" name="extensions" value="remove" bind:group={extensionMode} disabled={busy} />
            <span>{t("install.extRemove")}</span>
          </label>
        </fieldset>
      {/if}
      {#if planned.length}
        <Entitlements
          ids={planned}
          freeTeam={apple?.freeAccount ?? true}
          keepIds={keepOn}
          mainBundleId={info.bundles.find((b) => b.kind === "app")?.bundle_id ?? ""}
          paths={bundlePaths}
          bind:choices
          disabled={busy}
        />
      {/if}
      <label>
        <span>{t("install.displayName")}</span>
        <input type="text" bind:value={displayName} placeholder={info.name} disabled={busy} />
      </label>
      {#if apple}
        <p class="muted small">
          {t("install.signWith", { email: apple.email })}
          {#if (s?.appleAccounts.length ?? 0) > 1}<a href={href("devices")}>{t("install.changeApple")}</a>{/if}
        </p>
      {/if}
      {#if apple?.freeAccount}
        <p class="muted small">{t("install.freeLimits")}</p>
      {/if}
      {/if}
      <button class="button" type="button" disabled={!(asIsOn ? asIsReady : ready) || busy} onclick={() => install()}>
        {t("install.install", { device: device?.name ?? "iPhone" })}
      </button>
      {#if busy}
        <ProgressView event={progress} />
      {/if}
    </section>
  {/if}

  {#if certChoice}
    <section class="card step">
      <h2>{t("install.certLimit")}</h2>
      <p class="muted">{t("install.certLimitHint")}</p>
      {#each certChoice as c (c.serial)}
        <button class="button secondary" type="button" disabled={busy} onclick={() => install(c.serial)}>
          {t("install.revoke", { name: c.machine_name || c.name, expires: c.expires ?? "?" })}
        </button>
      {/each}
    </section>
  {/if}

  {#if failure}
    <p class="card bad" aria-live="polite">{failure}</p>
  {/if}

  {#if done}
    <section class="card step" aria-live="polite">
      <h2 class="ok">{t("install.done", { name: done.name })}</h2>
      {#if done.capabilities?.length}
        <ul class="caps-done">
          {#each done.capabilities as c (c.name)}
            <li class:warn={c.outcome !== "enabled"}>
              <strong>{c.name}</strong>:
              {c.outcome === "refused"
                ? t("install.got.refused", { detail: c.detail ?? "" })
                : c.outcome === "enabled" || c.outcome === "missing" || c.outcome === "off"
                  ? t(`install.got.${c.outcome}` as I18nKey)
                  : t(`install.cap.${c.outcome}` as I18nKey)}
            </li>
          {/each}
        </ul>
      {/if}
      {#if storeNote}<p class:ok={storeNote.ok} class:warn={!storeNote.ok} class="small">{storeNote.text}</p>{/if}
      <a class="button" href={href("apps")}>{t("install.toApps")}</a>
    </section>
  {/if}
</div>

<style>
  .library {
    display: grid;
    gap: 8px;
    padding-top: 4px;
    border-top: 1px solid var(--separator);
  }

  .library-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .library-title {
    font-weight: 600;
    font-size: 0.9rem;
  }

  .library-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
  }

  .library-list li {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .library-meta {
    display: grid;
    flex: 1;
    min-width: 0;
  }

  .library-name {
    overflow-wrap: anywhere;
  }

  .library .button.small {
    min-height: 36px;
    padding: 0 12px;
    flex: none;
  }

  .library .button.danger {
    color: var(--danger);
  }

  .page-install {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  .step {
    display: grid;
    gap: 12px;
  }

  .own {
    display: grid;
    gap: 4px;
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
  input[type="text"] {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
  }

  .url {
    display: grid;
    gap: 8px;
  }

  .check {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: var(--tap);
  }

  .check input {
    width: 22px;
    height: 22px;
  }

  .check span {
    font-weight: 400;
  }

  .caps-done {
    margin: 6px 0 0;
    padding-left: 1.2em;
    display: grid;
    gap: 4px;
  }

  .caps-done li.warn {
    color: var(--warning);
  }

  .choices {
    display: grid;
    margin: 0;
    padding: 0;
    border: 0;
  }

  .choices legend {
    padding: 0;
    font-weight: 600;
    font-size: 0.9rem;
  }

  .app-head {
    display: flex;
    gap: 12px;
    align-items: center;
  }

  .app-head img {
    border-radius: 14px;
  }

  .small {
    font-size: 0.85rem;
  }

  a.button {
    text-decoration: none;
    justify-self: start;
  }

  .warn-card,
  .warn {
    color: var(--warning);
  }

  .ok {
    color: var(--success);
  }

  .bad {
    color: var(--danger);
  }
</style>
