<script lang="ts">
  // Each App ID's entitlements, to give or leave out: on the install page
  // before installing, and on the Apps page for an installed app.
  import { errorText } from "../engine-client";
  import type { EntitlementChoices, EntitlementRow } from "../engine-client/protocol";
  import { choose, isOn, type PlannedAppId } from "../lib/entitlement-plan";
  import { t, type I18nKey } from "../lib/i18n";
  import { entitlementTable } from "./actions";

  interface Props {
    ids: PlannedAppId[];
    freeTeam: boolean;
    keepIds: boolean;
    mainBundleId: string;
    /** Every bundle's path. */
    paths: string[];
    /** By App ID bundle path. */
    choices: Record<string, EntitlementChoices>;
    disabled?: boolean;
    /** The last install's outcomes by capability name (an installed app). */
    results?: Record<string, { outcome: string; detail?: string }>;
  }

  let { ids, freeTeam, keepIds, mainBundleId, paths, choices = $bindable(), disabled = false, results }: Props = $props();

  let tables = $state<Record<string, EntitlementRow[]>>({});
  let failure = $state<string | null>(null);

  const request = $derived(
    JSON.stringify({
      appIds: ids.map((i) => ({ id: i.path, entitlements: i.entitlements })),
      freeTeam,
      keepIds,
      mainBundleId,
      paths,
    }),
  );

  $effect(() => {
    const req = request;
    let live = true;
    entitlementTable(JSON.parse(req)).then(
      (out) => {
        if (!live) return;
        tables = out;
        failure = null;
      },
      (e) => {
        if (live) failure = errorText(e);
      },
    );
    return () => {
      live = false;
    };
  });

  const byName = (a: EntitlementRow, b: EntitlementRow) => a.name.localeCompare(b.name);
  /** Grantable ones first, so a row stays where it is when it is toggled. */
  const grantableFirst = (rows: EntitlementRow[]) => [
    ...rows.filter((r) => r.grantable).sort(byName),
    ...rows.filter((r) => !r.grantable).sort(byName),
  ];

  function sections(rows: EntitlementRow[]) {
    const undeclared = rows.filter((r) => !r.declared);
    return {
      kept: rows.filter((r) => r.declared && r.outlook === "kept"),
      declared: grantableFirst(rows.filter((r) => r.declared && r.outlook !== "kept")),
      common: grantableFirst(undeclared.filter((r) => r.common)),
      more: grantableFirst(undeclared.filter((r) => !r.common)),
    };
  }

  function summary(path: string, rows: EntitlementRow[]): string {
    const c = choices[path];
    const asked = rows.filter((r) => r.declared && r.outlook !== "kept");
    const on = rows.filter((r) => r.outlook !== "kept" && isOn(r, c)).length;
    const off = asked.filter((r) => r.grantable && !isOn(r, c)).length;
    const cant = asked.filter((r) => !r.grantable).length;
    const parts = [t("ent.summary.on", { n: on })];
    if (off) parts.push(t("ent.summary.off", { n: off }));
    if (cant) parts.push(t("ent.summary.cant", { n: cant }));
    return parts.join(" · ");
  }

  function toggle(path: string, r: EntitlementRow, on: boolean) {
    choices = { ...choices, [path]: choose(choices[path], r, on) };
  }

  /** The row's state: its color and the line under its name. */
  function look(path: string, r: EntitlementRow): { cls: string; note: string | null } {
    const on = isOn(r, choices[path]);
    if (!r.grantable) {
      return { cls: r.declared ? "bad" : "dim", note: t(`install.cap.${r.outlook}` as I18nKey) };
    }
    if (r.declared && !on) return { cls: "warn", note: t("ent.off") };
    const last = on ? results?.[r.name] : undefined;
    if (last?.outcome === "refused") return { cls: "warn", note: t("install.got.refused", { detail: last.detail ?? "" }) };
    if (last?.outcome === "missing") return { cls: "warn", note: t("install.got.missing") };
    if (r.outlook === "app_groups") {
      return { cls: "", note: keepIds ? t("install.cap.app_groups_kept") : t("ent.groupsOurs") };
    }
    if (!r.declared && on) return { cls: "added", note: t("ent.added") };
    return { cls: "", note: null };
  }
</script>

{#snippet row(path: string, r: EntitlementRow)}
  {@const l = look(path, r)}
  <li class={l.cls}>
    <label class="ent">
      <input
        type="checkbox"
        checked={isOn(r, choices[path])}
        disabled={disabled || !r.grantable}
        onchange={(e) => toggle(path, r, e.currentTarget.checked)}
      />
      <span class="ent-text">
        <span class="ent-name">{r.name}</span>
        <code class="ent-key">{r.entitlements.join(", ")}</code>
        {#if l.note}<span class="ent-note">{l.note}</span>{/if}
      </span>
    </label>
  </li>
{/snippet}

<div class="ents">
  <div>
    <span class="ents-title">{t("ent.title")}</span>
    <p class="muted small">{t("ent.hint")}</p>
  </div>
  {#if failure}
    <p class="bad small">{t("ent.error", { error: failure })}</p>
  {/if}
  {#each ids as id, i (id.path)}
    {@const rows = tables[id.path]}
    <details class="ent-id" open={i === 0}>
      <summary>
        <code class="ident">{id.identifier}</code>
        <span class="muted small">
          {id.main ? t("ent.main") : id.label}{#if rows} · {summary(id.path, rows)}{/if}
        </span>
      </summary>
      {#if !rows}
        <p class="muted small">{t("ent.loading")}</p>
      {:else}
        {@const sec = sections(rows)}
        <ul class="ent-list">
          {#each sec.declared as r (r.name)}{@render row(id.path, r)}{/each}
          {#each sec.common as r (r.name)}{@render row(id.path, r)}{/each}
        </ul>
        {#if sec.more.length}
          <details class="more">
            <summary class="small">{t("ent.more", { n: sec.more.length })}</summary>
            <ul class="ent-list">
              {#each sec.more as r (r.name)}{@render row(id.path, r)}{/each}
            </ul>
          </details>
        {/if}
        {#if sec.kept.length}
          <p class="muted small">{t("ent.kept", { list: sec.kept.map((r) => r.name).join(", ") })}</p>
        {/if}
      {/if}
    </details>
  {/each}
</div>

<style>
  .ents {
    display: grid;
    gap: 8px;
  }

  .ents-title {
    font-weight: 600;
    font-size: 0.9rem;
  }

  p {
    margin: 0;
  }

  .small {
    font-size: 0.85rem;
  }

  .ent-id {
    border: 1px solid var(--separator);
    border-radius: 10px;
    padding: 0 12px;
  }

  .ent-id > summary {
    display: grid;
    gap: 2px;
    padding: 10px 0;
    cursor: pointer;
    list-style-position: outside;
  }

  .ident {
    overflow-wrap: anywhere;
    font-size: 0.88rem;
  }

  .ent-list {
    list-style: none;
    margin: 0;
    padding: 0 0 8px;
    display: grid;
  }

  .ent {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    min-height: var(--tap);
    padding: 6px 0;
  }

  .ent input {
    width: 22px;
    height: 22px;
    flex: none;
    margin: 1px 0 0;
  }

  .ent-text {
    display: grid;
    gap: 1px;
    min-width: 0;
  }

  .ent-key {
    font-size: 0.75rem;
    color: var(--text-2);
    overflow-wrap: anywhere;
  }

  .ent-note {
    font-size: 0.82rem;
  }

  li.warn .ent-name,
  li.warn .ent-note {
    color: var(--warning);
  }

  li.bad .ent-name,
  li.bad .ent-note {
    color: var(--danger);
  }

  li.dim .ent-name,
  li.dim .ent-note {
    color: var(--text-2);
  }

  li.added .ent-note {
    color: var(--success);
  }

  .more {
    padding-bottom: 8px;
  }

  .more > summary {
    cursor: pointer;
    color: var(--text-2);
    padding: 4px 0 8px;
  }

  .ent-id > p {
    padding-bottom: 10px;
  }

  .bad {
    color: var(--danger);
  }
</style>
