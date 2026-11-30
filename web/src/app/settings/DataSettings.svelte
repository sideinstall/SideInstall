<script lang="ts">
  // Settings › Data: the vault passphrase, export and import, keeping the
  // site's storage, expiry reminders (.ics), and starting over.
  import { t, locale } from "../../lib/i18n";
  import {
    app,
    changePassphrase,
    lock,
    removePassphrase,
    replaceState,
    requestPersist,
    resetAllData,
    saveState,
    setPassphrase,
    snapshotState,
  } from "../../state/app-state.svelte";
  import { exportBlob, importState, ImportError, saveBlobAs, type ImportMode } from "../../state/export";
  import { buildIcs, icsBlob, ICS_FILE_NAME, ICS_TEXT_EN, ICS_TEXT_ZH_TW } from "../../state/reminders";

  let pass1 = $state("");
  let pass2 = $state("");
  let current = $state("");
  let exportPass = $state("");
  let importMode = $state<ImportMode>("merge");
  let importPass = $state("");
  let importFile: File | null = null;
  let needsPass = $state(false);
  let message = $state<{ ok: boolean; text: string } | null>(null);
  let busy = $state(false);

  const s = $derived(app.state);

  async function run(fn: () => Promise<string>) {
    busy = true;
    message = null;
    try {
      message = { ok: true, text: await fn() };
    } catch (e) {
      message = { ok: false, text: e instanceof Error ? e.message : String(e) };
    } finally {
      busy = false;
    }
  }

  const doSetPass = () =>
    run(async () => {
      if (pass1 !== pass2) throw new Error(t("vault.mismatch"));
      if (app.encrypted) await changePassphrase(current, pass1);
      else await setPassphrase(pass1);
      pass1 = pass2 = current = "";
      return t("vault.saved");
    });

  const doRemovePass = () =>
    run(async () => {
      await removePassphrase(current);
      current = "";
      return t("vault.removed");
    });

  const doExport = () =>
    run(async () => {
      const state = snapshotState();
      if (!state) throw new Error("no state");
      const { blob, fileName } = await exportBlob(state, { passphrase: exportPass || undefined });
      saveBlobAs(blob, fileName);
      exportPass = "";
      return t("data.exported", { name: fileName });
    });

  function onImportFile(ev: Event) {
    importFile = (ev.currentTarget as HTMLInputElement).files?.[0] ?? null;
    needsPass = false;
  }

  const doImport = () =>
    run(async () => {
      const state = snapshotState();
      if (!state || !importFile) throw new Error(t("data.chooseFile"));
      if (importMode === "replace" && !confirm(t("data.replaceConfirm"))) return t("data.cancelled");
      try {
        const r = await importState(state, importFile, { mode: importMode, passphrase: importPass || undefined });
        await replaceState(r.state, r.warnings);
        importPass = "";
        needsPass = false;
        return t("data.imported");
      } catch (e) {
        if (e instanceof ImportError && e.code === "needs_passphrase") {
          needsPass = true;
          throw new Error(t("data.needsPass"));
        }
        throw e;
      }
    });

  const doPersist = () =>
    run(async () => ((await requestPersist()) ? t("data.persisted") : t("data.notPersisted")));

  function downloadIcs() {
    if (!s) return;
    const ics = buildIcs(s.apps, {
      daysBefore: s.reminders.daysBefore,
      devices: s.devices,
      url: `${location.origin}${location.pathname}#/apps`,
      text: locale() === "zh-TW" ? ICS_TEXT_ZH_TW : ICS_TEXT_EN,
    });
    saveBlobAs(icsBlob(ics), ICS_FILE_NAME);
  }

  const doReset = () =>
    run(async () => {
      if (!confirm(t("data.resetConfirm"))) return t("data.cancelled");
      await resetAllData();
      return t("data.resetDone");
    });
</script>

{#if s}
  <section class="card">
    <h2>{t("vault.title")}</h2>
    {#if !app.vault.available}
      <p class="warn">{t("vault.unavailable")}</p>
    {:else}
      <p class="muted">{app.encrypted ? t("vault.on") : t("vault.off")}</p>
      {#if app.encrypted}
        <label><span>{t("vault.current")}</span><input type="password" bind:value={current} autocomplete="current-password" /></label>
      {/if}
      <label><span>{t("vault.new")}</span><input type="password" bind:value={pass1} autocomplete="new-password" /></label>
      <label><span>{t("vault.again")}</span><input type="password" bind:value={pass2} autocomplete="new-password" /></label>
      <div class="actions">
        <button class="button" type="button" disabled={busy || !pass1 || (app.encrypted && !current)} onclick={doSetPass}>
          {app.encrypted ? t("vault.change") : t("vault.set")}
        </button>
        {#if app.encrypted}
          <button class="button secondary" type="button" disabled={busy || !current} onclick={doRemovePass}>{t("vault.remove")}</button>
          <button class="button secondary" type="button" disabled={busy} onclick={() => lock()}>{t("vault.lock")}</button>
        {/if}
      </div>
    {/if}
  </section>

  <section class="card">
    <h2>{t("data.title")}</h2>
    <p class="muted">{t("data.intro")}</p>
    <label><span>{t("data.exportPass")}</span><input type="password" bind:value={exportPass} autocomplete="new-password" /></label>
    <button class="button" type="button" disabled={busy} onclick={doExport}>{t("data.export")}</button>

    <label><span>{t("data.importFile")}</span><input type="file" accept=".json,application/json" onchange={onImportFile} /></label>
    <fieldset class="modes">
      <label class="check"><input type="radio" name="import-mode" value="merge" bind:group={importMode} /> <span>{t("data.merge")}</span></label>
      <label class="check"><input type="radio" name="import-mode" value="replace" bind:group={importMode} /> <span>{t("data.replace")}</span></label>
    </fieldset>
    {#if needsPass}
      <label><span>{t("data.importPass")}</span><input type="password" bind:value={importPass} /></label>
    {/if}
    <button class="button secondary" type="button" disabled={busy} onclick={doImport}>{t("data.import")}</button>

    <p class="muted">
      {t("data.storage", { where: app.storage === "indexeddb" ? "IndexedDB" : t("data.memory") })}
      {app.persisted ? t("data.isPersisted") : ""}
    </p>
    {#if !app.persisted}
      <button class="button secondary" type="button" disabled={busy} onclick={doPersist}>{t("data.persist")}</button>
    {/if}
  </section>

  <section class="card">
    <h2>{t("reminders.title")}</h2>
    <p class="muted">{t("reminders.intro")}</p>
    <label>
      <span>{t("reminders.days")}</span>
      <input type="number" min="0" max="6" bind:value={s.reminders.daysBefore} onchange={() => saveState()} />
    </label>
    <button class="button secondary" type="button" disabled={!s.apps.length} onclick={downloadIcs}>{t("reminders.ics")}</button>
  </section>

  <section class="card">
    <h2>{t("data.resetTitle")}</h2>
    <button class="button secondary danger" type="button" disabled={busy} onclick={doReset}>{t("data.reset")}</button>
  </section>

  {#if message}
    <p class:ok={message.ok} class:bad={!message.ok} aria-live="polite">{message.text}</p>
  {/if}
{/if}

<style>
  section {
    display: grid;
    gap: 10px;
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

  input[type="password"],
  input[type="number"] {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  .modes {
    border: 0;
    margin: 0;
    padding: 0;
    display: flex;
    gap: 16px;
    flex-wrap: wrap;
  }

  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: var(--tap);
  }

  .check span {
    font-weight: 400;
  }

  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .danger {
    color: var(--danger);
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
