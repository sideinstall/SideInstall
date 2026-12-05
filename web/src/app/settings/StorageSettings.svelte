<script lang="ts">
  // Settings › IPA storage (lib/ipa-storage.ts): off, the relay's own, or
  // a WebDAV folder, with a test that lists what is in it.
  import { engine, errorText } from "../../engine-client";
  import { checkWebdavUrl, type StorageSetting } from "../../lib/ipa-storage";
  import { t, type I18nKey } from "../../lib/i18n";
  import { parseRelayLink } from "../../lib/relay-rtc";
  import { app, saveState } from "../../state/app-state.svelte";
  import { connectionReady, listStoredIpas } from "../actions";

  type Kind = StorageSetting["kind"];
  const kinds: Kind[] = ["off", "relay", "webdav"];

  const s = $derived(app.state);
  const setting = $derived<StorageSetting>(s?.storage ?? { kind: "off" });
  /** The WebDAV fields, kept while another kind is picked. */
  let url = $state(app.state?.storage?.kind === "webdav" ? app.state.storage.url : "");
  let user = $state(app.state?.storage?.kind === "webdav" ? (app.state.storage.user ?? "") : "");
  let password = $state(app.state?.storage?.kind === "webdav" ? (app.state.storage.password ?? "") : "");
  let result = $state<{ ok: boolean; text: string } | null>(null);
  let testing = $state(false);

  async function save(kind: Kind) {
    if (!s) return;
    result = null;
    if (kind === "webdav") {
      const w: StorageSetting = { kind, url: url.trim() };
      if (user.trim()) w.user = user.trim();
      if (password) w.password = password;
      s.storage = w;
    } else {
      s.storage = { kind };
    }
    await saveState();
  }

  async function test() {
    testing = true;
    result = null;
    try {
      const list = await listStoredIpas();
      result = { ok: true, text: t("storage.testOk", { n: list.length }) };
      if (setting.kind === "relay") relayHas = true;
    } catch (e) {
      result = { ok: false, text: errorText(e) };
    } finally {
      testing = false;
    }
  }

  // Whether the relay in use keeps IPAs (its STATUS).
  let relayHas = $state<boolean | null>(null);
  $effect(() => {
    const c = app.state?.connection;
    relayHas = null;
    if (setting.kind !== "relay" || c?.mode !== "wisp" || !c.wispUrl || parseRelayLink(c.wispUrl)?.pairing) return;
    let live = true;
    void engine
      .call("relayStatus", {})
      .then((st) => {
        // No answer yet (the connection still starting): unknown.
        if (live && st) relayHas = !!st.storage;
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  });

  const urlProblem = $derived(setting.kind === "webdav" ? checkWebdavUrl(url) : null);
</script>

{#if s}
  <section class="card">
    <h2>{t("storage.title")}</h2>
    <p class="muted">{t("storage.intro")}</p>
    <fieldset class="segmented">
      <legend class="visually-hidden">{t("storage.title")}</legend>
      {#each kinds as kind (kind)}
        <label class:selected={setting.kind === kind}>
          <input type="radio" name="storage-kind" value={kind} checked={setting.kind === kind} onchange={() => save(kind)} />
          <span>{t(`storage.kind.${kind}` as I18nKey)}</span>
        </label>
      {/each}
    </fieldset>
    {#if setting.kind === "relay"}
      <p class="muted small">{t("storage.relayHint")}</p>
      {#if relayHas !== null}
        <p class:ok={relayHas} class:warn={!relayHas} class="small">{relayHas ? t("storage.relayHas") : t("storage.relayHasNot")}</p>
      {/if}
    {:else if setting.kind === "webdav"}
      <label>
        <span>{t("storage.url")}</span>
        <input
          type="url"
          bind:value={url}
          onchange={() => save("webdav")}
          placeholder="https://nas.local:5006/sideinstall/"
          autocomplete="off"
          spellcheck="false"
        />
      </label>
      {#if urlProblem}<p class="warn small">{t(urlProblem)}</p>{/if}
      <small class="muted">{t("storage.urlHint")}</small>
      <div class="pair">
        <label>
          <span>{t("storage.user")}</span>
          <input type="text" bind:value={user} onchange={() => save("webdav")} autocomplete="off" spellcheck="false" />
        </label>
        <label>
          <span>{t("storage.password")}</span>
          <input type="password" bind:value={password} onchange={() => save("webdav")} autocomplete="new-password" />
        </label>
      </div>
    {/if}
    {#if setting.kind !== "off"}
      <div class="actions">
        <button class="button secondary" type="button" disabled={testing || !connectionReady() || !!urlProblem} onclick={test}>
          {t("storage.test")}
        </button>
      </div>
      {#if result}<p class:ok={result.ok} class:bad={!result.ok} class="small" aria-live="polite">{result.text}</p>{/if}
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

  .small,
  small {
    font-size: 0.85rem;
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
  input[type="text"],
  input[type="password"] {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
    box-sizing: border-box;
    font-size: max(16px, 1rem);
  }

  .pair {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: 8px;
  }

  .actions {
    display: flex;
    gap: 8px;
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
