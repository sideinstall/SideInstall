<script lang="ts">
  // AltStore/SideStore sources: add, refresh, browse, install, updates.
  import { engine, errorText } from "../engine-client";
  import { t } from "../lib/i18n";
  import { href } from "../lib/routes";
  import { app, saveState } from "../state/app-state.svelte";
  import {
    fetchSource,
    findUpdates,
    latestVersion,
    parsedSources,
    toSourceRecord,
    type ParsedSourceEntry,
    type SourceApp,
  } from "../state/sources";

  const s = $derived(app.state);
  const entries = $derived<ParsedSourceEntry[]>(s ? parsedSources(s.sources) : []);
  const updates = $derived(s ? findUpdates(s.apps, s.sources) : []);

  let url = $state("");
  let busy = $state<string | null>(null);
  let failure = $state<string | null>(null);
  let open = $state<string | null>(null);

  /** Sources without CORS headers come through the relay (the engine). */
  const viaEngine = (u: string) => engine.call("fetchText", { url: u });

  async function add() {
    if (!s || !url.trim()) return;
    busy = "add";
    failure = null;
    try {
      const fetched = await fetchSource(url.trim(), viaEngine);
      const record = toSourceRecord(fetched);
      s.sources = [...s.sources.filter((x) => x.url !== record.url), record];
      await saveState();
      url = "";
      open = record.url;
    } catch (e) {
      failure = errorText(e);
    } finally {
      busy = null;
    }
  }

  async function refreshAll() {
    if (!s) return;
    busy = "refresh";
    failure = null;
    const next = [];
    for (const r of s.sources) {
      try {
        next.push(toSourceRecord(await fetchSource(r.url, viaEngine)));
      } catch (e) {
        next.push(r);
        failure = `${r.name}: ${errorText(e)}`;
      }
    }
    s.sources = next;
    await saveState();
    busy = null;
  }

  async function remove(u: string) {
    if (!s || !confirm(t("sources.removeConfirm"))) return;
    s.sources = s.sources.filter((x) => x.url !== u);
    await saveState();
  }

  function installHref(sourceUrl: string, a: SourceApp): string | null {
    const v = latestVersion(a);
    if (!v) return null;
    const q = new URLSearchParams({ url: v.downloadURL, source: sourceUrl, bundle: a.bundleIdentifier });
    return `${href("install")}?${q}`;
  }

  function size(n?: number): string {
    return n ? `${(n / 1e6).toFixed(1)} MB` : "";
  }
</script>

<div class="page-sources">
  {#if updates.length}
    <section class="card">
      <h2>{t("sources.updates")}</h2>
      <ul class="plain">
        {#each updates as u (u.app.bundleId)}
          <li class="row">
            <span><strong>{u.app.name}</strong> <span class="muted">{u.current} → {u.latest.version}</span></span>
            <a
              class="button small"
              href={`${href("install")}?${new URLSearchParams({ url: u.latest.downloadURL, source: u.sourceUrl, bundle: u.sourceApp.bundleIdentifier })}`}
            >
              {t("sources.update")}
            </a>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <section class="card">
    <h2>{t("sources.add")}</h2>
    <form class="add" onsubmit={(e) => { e.preventDefault(); add(); }}>
      <input type="url" bind:value={url} placeholder="https://…/apps.json" autocomplete="off" spellcheck="false" />
      <button class="button" type="submit" disabled={busy !== null || !url.trim()}>{t("sources.addButton")}</button>
    </form>
    <small class="muted">{t("sources.addHint")}</small>
    {#if failure}<p class="bad">{failure}</p>{/if}
  </section>

  {#if entries.length}
    <div class="head">
      <p class="muted">{t("sources.count", { n: entries.length })}</p>
      <button class="button secondary small" type="button" disabled={busy !== null} onclick={refreshAll}>
        {busy === "refresh" ? t("sources.refreshing") : t("sources.refresh")}
      </button>
    </div>
    {#each entries as e (e.url)}
      <section class="card source">
        <button class="source-head" type="button" onclick={() => (open = open === e.url ? null : e.url)} aria-expanded={open === e.url}>
          {#if e.source.iconURL}<img src={e.source.iconURL} alt="" width="40" height="40" />{/if}
          <span class="title">
            <strong>{e.source.name}</strong>
            <span class="muted">{t("sources.apps", { n: e.source.apps.length })}</span>
          </span>
        </button>
        {#if open === e.url}
          <ul class="plain apps">
            {#each e.source.apps as a (a.bundleIdentifier)}
              {@const v = latestVersion(a)}
              {@const link = installHref(e.url, a)}
              <li class="app">
                {#if a.iconURL}<img src={a.iconURL} alt="" width="44" height="44" loading="lazy" />{/if}
                <span class="meta">
                  <strong>{a.name}</strong>
                  <span class="muted">{v?.version ?? "?"}{v?.size ? ` · ${size(v.size)}` : ""}{a.developerName ? ` · ${a.developerName}` : ""}</span>
                  {#if a.subtitle}<span class="muted small">{a.subtitle}</span>{/if}
                </span>
                {#if link}<a class="button small" href={link}>{t("sources.install")}</a>{/if}
              </li>
            {/each}
          </ul>
          <button class="button secondary small" type="button" onclick={() => remove(e.url)}>{t("sources.remove")}</button>
        {/if}
      </section>
    {/each}
  {:else}
    <p class="muted intro">{t("sources.none")}</p>
  {/if}
</div>

<style>
  .page-sources {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  h2,
  p {
    margin: 0;
  }

  .card {
    display: grid;
    gap: 10px;
  }

  .intro {
    margin: 0 4px;
  }

  .add {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 8px;
  }

  input[type="url"] {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  small,
  .small {
    font-size: 0.82rem;
  }

  .head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin: 0 4px;
  }

  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }

  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }

  .source-head {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: var(--tap);
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .source-head img,
  .app img {
    border-radius: 10px;
  }

  .title,
  .meta {
    display: grid;
    gap: 2px;
    min-width: 0;
  }

  .app {
    display: grid;
    grid-template-columns: 44px minmax(0, 1fr) auto;
    gap: 10px;
    align-items: center;
  }

  .button.small {
    min-height: 36px;
    padding: 0 12px;
    text-decoration: none;
  }

  .bad {
    color: var(--danger);
  }
</style>
