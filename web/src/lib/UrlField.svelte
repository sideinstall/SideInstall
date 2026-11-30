<script lang="ts">
  import { t, type I18nKey } from "./i18n";
  import type { UrlCheck } from "../state/settings";

  interface Props {
    id: string;
    label: string;
    value: string;
    defaultValue: string;
    check: UrlCheck;
    hint?: string;
    /** Extra line about the current value, e.g. how it will be read. */
    detail?: string;
  }

  let { id, label, value = $bindable(), defaultValue, check, hint, detail }: Props = $props();

  const message = $derived(
    check.problem
      ? t(`url.${check.problem}` as I18nKey)
      : check.note
        ? t(`url.${check.note}` as I18nKey)
        : null,
  );
</script>

<div class="field">
  <div class="head">
    <label for={id}>{label}</label>
    {#if value.trim() !== defaultValue}
      <button class="reset" type="button" onclick={() => (value = defaultValue)}>{t("settings.reset")}</button>
    {/if}
  </div>
  <!-- type="text": the emulator default is a site-relative path, which type="url" rejects. -->
  <input
    {id}
    type="text"
    inputmode="url"
    bind:value
    autocomplete="off"
    autocapitalize="off"
    spellcheck="false"
    aria-invalid={check.problem ? "true" : undefined}
    aria-describedby={message ? `${id}-message` : undefined}
  />
  {#if message}
    <small id="{id}-message" class:bad={!!check.problem} class:warn={!check.problem}>{message}</small>
  {/if}
  {#if detail}
    <small class="muted mono">{detail}</small>
  {/if}
  {#if hint}
    <small class="muted">{hint}</small>
  {/if}
</div>

<style>
  .field {
    display: grid;
    gap: 6px;
    min-width: 0;
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    min-height: 28px;
  }

  label {
    font-weight: 600;
    font-size: 0.9rem;
  }

  /* Looks like a text link but keeps a 44px tap area. */
  .reset {
    min-height: var(--tap);
    margin: -8px -8px -8px 0;
    padding: 0 8px;
    border: 0;
    background: none;
    color: var(--accent);
    font-size: 0.9rem;
    cursor: pointer;
    white-space: nowrap;
  }

  input {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
  }

  input[aria-invalid="true"] {
    border-color: var(--danger);
  }

  small {
    font-size: 0.82rem;
    overflow-wrap: anywhere;
  }

  .bad {
    color: var(--danger);
  }

  .warn {
    color: var(--warning);
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
  }
</style>
