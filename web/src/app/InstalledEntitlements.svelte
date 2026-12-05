<script lang="ts">
  // An installed app's entitlements as the iPhone shows them: what each App
  // ID's profile allows and what the app's signature has. To see, not to
  // change: changing them takes the IPA (Entitlements.svelte).
  import { errorText } from "../engine-client";
  import type { SeenEntitlement } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import type { AppRecord } from "../state/types";
  import { installedEntitlements, type SeenAppId } from "./actions";

  interface Props {
    app: AppRecord;
    /** The device can be reached (a connection is set up). */
    ready: boolean;
    disabled?: boolean;
    /** All the panel shows (apps whose entitlements can't be managed here). */
    only?: boolean;
  }

  let { app, ready, disabled = false, only = false }: Props = $props();

  /** undefined: not read yet; null: the app isn't on the iPhone. */
  let seen = $state<SeenAppId[] | null | undefined>(undefined);
  let reading = $state(false);
  let failure = $state<string | null>(null);

  async function read() {
    reading = true;
    failure = null;
    try {
      seen = await installedEntitlements(app);
    } catch (e) {
      failure = errorText(e);
    } finally {
      reading = false;
    }
  }

  const shown = (rows: SeenEntitlement[]) => rows.filter((r) => !r.kept);

  function summary(id: SeenAppId): string {
    const rows = shown(id.rows);
    const allowed = rows.filter((r) => r.allowed).length;
    if (!id.signed) return t("seen.summaryAllowed", { allowed });
    return t("seen.summary", { allowed, signed: rows.filter((r) => r.signed).length });
  }

  function look(r: SeenEntitlement): { cls: string; note: string | null } {
    if (r.allowed && r.signed === false) return { cls: "dim", note: t("seen.unused") };
    if (r.signed && r.allowed === false) return { cls: "warn", note: t("seen.extra") };
    return { cls: "", note: null };
  }

  const mark = (v: boolean | null) => (v === null ? "?" : v ? "✓" : "—");
  /** An extension's label: the last part of its identifier. */
  const tail = (identifier: string) => identifier.split(".").pop() ?? identifier;
</script>

<div class="seen">
  <div class="head">
    <div>
      <span class="title">{t("seen.title")}</span>
      <p class="muted small">{t("seen.hint")}</p>
    </div>
    <button class="button secondary small" type="button" disabled={!ready || disabled || reading} onclick={read}>
      {seen === undefined ? (only ? t("seen.read") : t("seen.compare")) : t("seen.reread")}
    </button>
  </div>
  {#if reading}
    <p class="muted small">{t("seen.reading")}</p>
  {:else if failure}
    <p class="bad small">{failure}</p>
  {:else if seen === null}
    <p class="muted small">{t("seen.notInstalled")}</p>
  {/if}
  {#if seen}
    {#each seen as id, i (id.identifier)}
      {@const rows = shown(id.rows)}
      {@const kept = id.rows.filter((r) => r.kept)}
      <details class="seen-id" open={i === 0}>
        <summary>
          <code class="ident">{id.identifier}</code>
          <span class="muted small">{id.main ? t("ent.main") : `${t("seen.extension")} ${tail(id.identifier)}`} · {summary(id)}</span>
        </summary>
        {#if !id.profile}<p class="warn small">{t("seen.noProfile")}</p>{/if}
        {#if !id.signed}<p class="muted small">{id.main ? t("seen.noSigned") : t("seen.noSignedExt")}</p>{/if}
        {#if rows.length}
          <ul class="seen-list">
            {#each rows as r (r.name)}
              {@const l = look(r)}
              <li class={l.cls}>
                <span class="name">{r.name}</span>
                <code class="keys">{r.entitlements.join(", ")}</code>
                <span class="marks small">
                  {t("seen.inProfile")} {mark(r.allowed)}{#if id.signed}{` · ${t("seen.inSignature")} ${mark(r.signed)}`}{/if}
                </span>
                {#if l.note}<span class="note">{l.note}</span>{/if}
              </li>
            {/each}
          </ul>
        {:else if id.profile || id.signed}
          <p class="muted small">{t("seen.none")}</p>
        {/if}
        {#if kept.length}
          <p class="muted small">{t("ent.kept", { list: kept.map((r) => r.name).join(", ") })}</p>
        {/if}
      </details>
    {/each}
  {/if}
</div>

<style>
  .seen {
    display: grid;
    gap: 8px;
  }

  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }

  .title {
    font-weight: 600;
    font-size: 0.9rem;
  }

  p {
    margin: 0;
  }

  .small {
    font-size: 0.85rem;
  }

  .button.small {
    min-height: 36px;
    padding: 0 12px;
    flex: none;
  }

  .seen-id {
    border: 1px solid var(--separator);
    border-radius: 10px;
    padding: 0 12px;
  }

  .seen-id > summary {
    display: grid;
    gap: 2px;
    padding: 10px 0;
    cursor: pointer;
    list-style-position: outside;
  }

  .seen-id > p {
    padding-bottom: 8px;
  }

  .ident {
    overflow-wrap: anywhere;
    font-size: 0.88rem;
  }

  .seen-list {
    list-style: none;
    margin: 0;
    padding: 0 0 8px;
    display: grid;
  }

  .seen-list li {
    display: grid;
    gap: 1px;
    padding: 6px 0;
  }

  .keys {
    font-size: 0.75rem;
    color: var(--text-2);
    overflow-wrap: anywhere;
  }

  .marks {
    color: var(--text-2);
  }

  .note {
    font-size: 0.82rem;
  }

  li.dim .name,
  li.dim .note {
    color: var(--text-2);
  }

  li.warn .name,
  li.warn .note,
  .warn {
    color: var(--warning);
  }

  .bad {
    color: var(--danger);
  }
</style>
