<script lang="ts">
  import Icon from "../lib/Icon.svelte";
  import UrlField from "../lib/UrlField.svelte";
  import { t, type I18nKey } from "../lib/i18n";
  import { devNav, href } from "../lib/routes";
  import {
    APPLE_MUSIC_APK,
    DEFAULT_ANISETTE_SERVER,
    DEFAULT_EMULATOR_WASM,
    checkEmulatorUrl,
    checkLibraryUrl,
    checkServerUrl,
    libraryUrlKind,
    type AnisetteMode,
  } from "../state/settings";
  import { app } from "../state/app-state.svelte";
  import ConnectionSettings from "./settings/ConnectionSettings.svelte";
  import DataSettings from "./settings/DataSettings.svelte";
  import NetDebug from "./settings/NetDebug.svelte";
  import StorageSettings from "./settings/StorageSettings.svelte";

  // Saved as typed (the store autosaves), like iOS Settings. Consumers check
  // the values again before use.
  const modes: AnisetteMode[] = ["remote", "local"];
  const settings = $derived(app.state!.settings);
  const anisette = $derived(settings.anisette);
  const libraryUrl = $derived(anisette.local.libraryUrl.trim());
</script>

<div class="settings">
  <ConnectionSettings />
  <StorageSettings />
  <section class="card moved">
    <h2>{t("apple.title")}</h2>
    <p class="muted">{t("apple.moved")} <a href={`${href("devices")}?apple`}>{t("apple.goDevices")}</a></p>
  </section>

  <section aria-labelledby="anisette-title">
    <h2 id="anisette-title">{t("anisette.title")}</h2>
    <div class="card group">
      <p class="muted lead">{t("anisette.intro")}</p>

      <fieldset class="segmented">
        <legend class="visually-hidden">{t("anisette.mode")}</legend>
        {#each modes as mode (mode)}
          <label class:selected={anisette.mode === mode}>
            <input type="radio" name="anisette-mode" value={mode} bind:group={settings.anisette.mode} />
            <span>{t(`anisette.mode.${mode}` as I18nKey)}</span>
          </label>
        {/each}
      </fieldset>

      {#if anisette.mode === "remote"}
        <UrlField
          id="anisette-server"
          label={t("anisette.serverUrl")}
          bind:value={settings.anisette.remote.serverUrl}
          defaultValue={DEFAULT_ANISETTE_SERVER}
          check={checkServerUrl(anisette.remote.serverUrl)}
          hint={t("anisette.serverHint")}
        />
      {:else}
        <p class="muted lead">{t("anisette.localIntro")}</p>
        <UrlField
          id="anisette-library"
          label={t("anisette.libraryUrl")}
          bind:value={settings.anisette.local.libraryUrl}
          defaultValue={APPLE_MUSIC_APK}
          check={checkLibraryUrl(anisette.local.libraryUrl)}
          detail={libraryUrlKind(libraryUrl) === "folder" ? t("anisette.libraryFolder", { url: libraryUrl }) : undefined}
          hint={t("anisette.libraryHint")}
        />
        <UrlField
          id="anisette-emulator"
          label={t("anisette.emulatorUrl")}
          bind:value={settings.anisette.local.emulatorUrl}
          defaultValue={DEFAULT_EMULATOR_WASM}
          check={checkEmulatorUrl(anisette.local.emulatorUrl)}
          hint={t("anisette.emulatorHint")}
        />
        <p class="notice">{t("anisette.localNotice")}</p>
      {/if}
    </div>
  </section>

  <DataSettings />

  <NetDebug />

  <section aria-labelledby="dev-title">
    <h2 id="dev-title">{t("settings.devTools")}</h2>
    <ul class="card list">
      {#each devNav as item (item.id)}
        <li>
          <a href={href(item.id)}>
            <Icon name={item.icon} size={22} />
            <span>{t(item.label)}</span>
            <span class="chevron" aria-hidden="true">›</span>
          </a>
        </li>
      {/each}
    </ul>
  </section>
</div>

<style>
  .settings {
    display: grid;
    gap: 24px;
    max-width: var(--content-max);
  }

  h2 {
    margin: 8px 4px;
    font-size: 0.85rem;
    font-weight: 600;
    color: var(--text-2);
  }

  .group {
    display: grid;
    gap: 16px;
  }

  .lead {
    margin: 0;
  }


  .notice {
    margin: 0;
    padding: 10px 12px;
    border-radius: 10px;
    background: color-mix(in srgb, var(--warning) 14%, transparent);
    font-size: 0.9rem;
  }

  /* Two-option segmented control built from native radio buttons. */
  .segmented {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 2px;
    margin: 0;
    padding: 2px;
    border: 0;
    border-radius: 10px;
    background: var(--segment-track);
  }

  .segmented label {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    min-height: var(--tap);
    padding: 0 8px;
    border-radius: 8px;
    font-weight: 600;
    font-size: 0.95rem;
    text-align: center;
    cursor: pointer;
  }

  .segmented label.selected {
    background: var(--segment-thumb);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.14);
  }

  .segmented input {
    position: absolute;
    inset: 0;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }

  .segmented label:has(input:focus-visible) {
    outline: 3px solid color-mix(in srgb, var(--accent) 60%, transparent);
    outline-offset: 2px;
  }

  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .list {
    margin: 0;
    padding: 0 0 0 16px;
    list-style: none;
  }

  .list a {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: var(--tap);
    padding-right: 16px;
    color: var(--text);
    text-decoration: none;
  }

  .chevron {
    margin-left: auto;
    color: var(--text-2);
    font-size: 1.4rem;
  }
</style>
