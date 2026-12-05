<script lang="ts">
  // Settings › Data: encryption (a passphrase, a passkey, or both), export
  // and import (locked either way), keeping the site's storage, expiry
  // reminders (.ics), and starting over.
  import { t, locale } from "../../lib/i18n";
  import {
    addPasskey,
    app,
    changePassphrase,
    lock,
    removePasskey,
    removePassphrase,
    replaceState,
    requestPersist,
    resetAllData,
    saveState,
    setPassphrase,
    snapshotState,
  } from "../../state/app-state.svelte";
  import { exportBlob, importState, ImportError, saveBlobAs, type ImportMode } from "../../state/export";
  import { clearIpas, keptIpaTotal } from "../../state/ipa-store";
  import { keyErrorText } from "../../lib/key-errors";
  import {
    createPasskey,
    finishPasskey,
    passkeyOutput,
    passkeysAvailable,
    passkeySecretForNewFile,
  } from "../../lib/passkey";
  import type { PasskeySecret } from "../../state/vault";
  import { buildIcs, icsBlob, ICS_FILE_NAME, ICS_TEXT_EN, ICS_TEXT_ZH_TW } from "../../state/reminders";

  let pass1 = $state("");
  let pass2 = $state("");
  let current = $state("");
  let exportPass = $state("");
  /** How to lock an export. */
  let exportLock = $state<"none" | "passphrase" | "passkey" | "both">("passphrase");
  let importMode = $state<ImportMode>("merge");
  let importPass = $state("");
  let importFile: File | null = null;
  /** The file is encrypted: what opens it. */
  let needs = $state<{ passphrase: boolean; passkey: boolean } | null>(null);
  let passkeys = $state(false);
  /** Made, waiting for the tap that gets its key (Safari). */
  let pendingPasskey = $state<Omit<PasskeySecret, "output"> | null>(null);
  void passkeysAvailable().then((ok) => (passkeys = ok));
  let message = $state<{ ok: boolean; text: string } | null>(null);
  let busy = $state(false);

  const s = $derived(app.state);

  async function run(fn: () => Promise<string>) {
    busy = true;
    message = null;
    try {
      message = { ok: true, text: await fn() };
    } catch (e) {
      message = { ok: false, text: keyErrorText(e) };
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

  const lastMethod = () => app.methods.passkeys.length + (app.methods.passphrase ? 1 : 0) <= 1;

  const doRemovePass = () =>
    run(async () => {
      if (lastMethod() && !confirm(t("vault.removeLast"))) return t("data.cancelled");
      await removePassphrase(current);
      current = "";
      return app.encrypted ? t("vault.removedKeepPasskey") : t("vault.removed");
    });

  // Straight from the tap: WebAuthn needs the user's gesture, one per request.
  const doAddPasskey = () =>
    run(async () => {
      const made = await createPasskey();
      if (!made.output) {
        pendingPasskey = made;
        return t("vault.passkeyFinishHint");
      }
      await addPasskey({ ...made, output: made.output });
      return t("vault.passkeyAdded");
    });

  const doFinishPasskey = () =>
    run(async () => {
      if (!pendingPasskey) return "";
      await addPasskey(await finishPasskey(pendingPasskey));
      pendingPasskey = null;
      return t("vault.passkeyAdded");
    });

  const doRemovePasskey = (id: string) =>
    run(async () => {
      if (lastMethod() && !confirm(t("vault.removeLast"))) return t("data.cancelled");
      await removePasskey(id);
      return app.encrypted ? t("vault.passkeyRemoved") : t("vault.removed");
    });

  const exportNeedsPass = $derived(exportLock === "passphrase" || exportLock === "both");
  const exportNeedsPasskey = $derived(exportLock === "passkey" || exportLock === "both");

  const doExport = () =>
    run(async () => {
      const state = snapshotState();
      if (!state) throw new Error("no state");
      if (exportNeedsPass && !exportPass) throw new Error(t("data.exportPassMissing"));
      const passkey = exportNeedsPasskey ? await passkeySecretForNewFile(app.methods.passkeys) : undefined;
      const { blob, fileName } = await exportBlob(state, { passphrase: exportNeedsPass ? exportPass : undefined, passkey });
      saveBlobAs(blob, fileName);
      exportPass = "";
      return t("data.exported", { name: fileName });
    });

  function onImportFile(ev: Event) {
    importFile = (ev.currentTarget as HTMLInputElement).files?.[0] ?? null;
    needs = null;
  }

  const doImport = (withPasskey = false) =>
    run(async () => {
      const state = snapshotState();
      if (!state || !importFile) throw new Error(t("data.chooseFile"));
      if (importMode === "replace" && !confirm(t("data.replaceConfirm"))) return t("data.cancelled");
      try {
        const r = await importState(state, importFile, {
          mode: importMode,
          passphrase: withPasskey ? undefined : importPass || undefined,
          passkey: withPasskey ? passkeyOutput : undefined,
        });
        await replaceState(r.state, r.warnings);
        importPass = "";
        needs = null;
        return t("data.imported");
      } catch (e) {
        if (e instanceof ImportError && e.code === "needs_passphrase") {
          needs = { passphrase: !!e.methods?.passphrase, passkey: !!e.methods?.passkeys.length };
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
      kept = await keptIpaTotal();
      return t("data.resetDone");
    });

  /** IPAs kept in this browser for reinstalls (state/ipa-store.ts). */
  let kept = $state<{ count: number; bytes: number }>({ count: 0, bytes: 0 });
  void keptIpaTotal().then((k) => (kept = k));

  const doClearIpas = () =>
    run(async () => {
      await clearIpas();
      for (const a of s?.apps ?? []) delete a.keptIpa;
      await saveState();
      kept = await keptIpaTotal();
      return t("data.clearIpasDone");
    });
</script>

{#if s}
  <section class="card">
    <h2>{t("vault.title")}</h2>
    {#if !app.vault.available}
      <p class="warn">{t("vault.unavailable")}</p>
    {:else}
      <p class="muted">
        {#if !app.encrypted}
          {t("vault.off")}
        {:else}
          {t("vault.onWith", {
            methods: [app.methods.passphrase ? t("vault.methodPassphrase") : "", app.methods.passkeys.length ? t("vault.methodPasskey") : ""]
              .filter(Boolean)
              .join(t("vault.and")),
          })}
        {/if}
      </p>

      <h3>{t("vault.passphraseTitle")}</h3>
      {#if app.methods.passphrase}
        <label><span>{t("vault.current")}</span><input type="password" bind:value={current} autocomplete="current-password" /></label>
      {/if}
      <label><span>{t("vault.new")}</span><input type="password" bind:value={pass1} autocomplete="new-password" /></label>
      <label><span>{t("vault.again")}</span><input type="password" bind:value={pass2} autocomplete="new-password" /></label>
      <div class="actions">
        <button class="button" type="button" disabled={busy || !pass1 || (app.methods.passphrase && !current)} onclick={doSetPass}>
          {app.methods.passphrase ? t("vault.change") : t("vault.set")}
        </button>
        {#if app.methods.passphrase}
          <button class="button secondary" type="button" disabled={busy || !current} onclick={doRemovePass}>{t("vault.remove")}</button>
        {/if}
      </div>

      <h3>{t("vault.passkeyTitle")}</h3>
      {#if !passkeys && !app.methods.passkeys.length}
        <p class="muted">{t("vault.passkeyUnavailable")}</p>
      {:else}
        <p class="muted">{t("vault.passkeyHint")}</p>
        <div class="actions">
          {#if app.methods.passkeys.length}
            {#each app.methods.passkeys as id (id)}
              <button class="button secondary" type="button" disabled={busy} onclick={() => doRemovePasskey(id)}>{t("vault.passkeyRemove")}</button>
            {/each}
          {:else if pendingPasskey}
            <button class="button" type="button" disabled={busy} onclick={doFinishPasskey}>{t("vault.passkeyFinish")}</button>
          {:else}
            <button class="button" type="button" disabled={busy} onclick={doAddPasskey}>{t("vault.passkeyAdd")}</button>
          {/if}
        </div>
      {/if}

      {#if app.encrypted}
        <div class="actions">
          <button class="button secondary" type="button" disabled={busy} onclick={() => lock()}>{t("vault.lock")}</button>
        </div>
      {/if}
    {/if}
  </section>

  <section class="card">
    <h2>{t("data.title")}</h2>
    <p class="muted">{t("data.intro")}</p>
    <fieldset class="modes">
      <legend>{t("data.exportLock")}</legend>
      <label class="check"><input type="radio" name="export-lock" value="passphrase" bind:group={exportLock} /> <span>{t("data.lockPassphrase")}</span></label>
      {#if passkeys || app.methods.passkeys.length}
        <label class="check"><input type="radio" name="export-lock" value="passkey" bind:group={exportLock} /> <span>{t("data.lockPasskey")}</span></label>
        <label class="check"><input type="radio" name="export-lock" value="both" bind:group={exportLock} /> <span>{t("data.lockBoth")}</span></label>
      {/if}
      <label class="check"><input type="radio" name="export-lock" value="none" bind:group={exportLock} /> <span>{t("data.lockNone")}</span></label>
    </fieldset>
    {#if exportNeedsPass}
      <label><span>{t("data.exportPass")}</span><input type="password" bind:value={exportPass} autocomplete="new-password" /></label>
    {/if}
    {#if exportNeedsPasskey}
      <small class="muted">{t("data.exportPasskeyHint")}</small>
    {/if}
    <button class="button" type="button" disabled={busy || (exportNeedsPass && !exportPass)} onclick={doExport}>{t("data.export")}</button>

    <label><span>{t("data.importFile")}</span><input type="file" accept=".json,application/json" onchange={onImportFile} /></label>
    <fieldset class="modes">
      <label class="check"><input type="radio" name="import-mode" value="merge" bind:group={importMode} /> <span>{t("data.merge")}</span></label>
      <label class="check"><input type="radio" name="import-mode" value="replace" bind:group={importMode} /> <span>{t("data.replace")}</span></label>
    </fieldset>
    {#if needs?.passphrase}
      <label><span>{t("data.importPass")}</span><input type="password" bind:value={importPass} /></label>
    {/if}
    <div class="actions">
      {#if needs?.passkey}
        <button class="button" type="button" disabled={busy} onclick={() => doImport(true)}>{t("data.importPasskey")}</button>
      {/if}
      {#if !needs || needs.passphrase}
        <button class="button secondary" type="button" disabled={busy || (needs?.passphrase && !importPass)} onclick={() => doImport()}>
          {t("data.import")}
        </button>
      {/if}
    </div>

    <p class="muted">
      {t("data.storage", { where: app.storage === "indexeddb" ? "IndexedDB" : t("data.memory") })}
      {app.persisted ? t("data.isPersisted") : ""}
    </p>
    {#if !app.persisted}
      <button class="button secondary" type="button" disabled={busy} onclick={doPersist}>{t("data.persist")}</button>
    {/if}
    {#if kept.count}
      <p class="muted">{t("data.keptIpas", { count: kept.count, size: `${(kept.bytes / 1e6).toFixed(1)} MB` })}</p>
      <button class="button secondary" type="button" disabled={busy} onclick={doClearIpas}>{t("data.clearIpas")}</button>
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
  h3,
  p {
    margin: 0;
  }

  h3 {
    font-size: 0.95rem;
    margin-top: 6px;
  }

  legend {
    font-weight: 600;
    font-size: 0.9rem;
    padding: 0;
    margin-bottom: 2px;
    width: 100%;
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
    gap: 0 16px;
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
