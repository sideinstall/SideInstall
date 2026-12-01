<script lang="ts">
  // Apps › Apps from other tools: finds apps that SideStore, AltStore or
  // Xcode signed with an Apple ID signed in here (state/adopt.ts reads their
  // profiles), and records the ones picked so the Apps page refreshes them.
  import { errorText } from "../engine-client";
  import { t } from "../lib/i18n";
  import type { DeviceRecord } from "../state/types";
  import { adoptApps, connectionReady, daysLeft, scanDevice, type DeviceScan, type FoundOnDevice } from "./actions";

  let { device, disabled = false }: { device: DeviceRecord; disabled?: boolean } = $props();

  let busy = $state(false);
  let scan = $state<DeviceScan | null>(null);
  let picked = $state<Record<string, boolean>>({});
  let failure = $state<string | null>(null);
  let done = $state<string | null>(null);

  /** Its certificate is still on the team, or Apple couldn't say. */
  const usable = (f: FoundOnDevice) => f.live === null || f.live.length > 0;
  const chosen = $derived(scan ? scan.found.filter((f) => usable(f) && picked[f.bundleId]) : []);

  async function find() {
    busy = true;
    failure = null;
    done = null;
    scan = null;
    try {
      const r = await scanDevice(device);
      picked = Object.fromEntries(r.found.filter(usable).map((f) => [f.bundleId, true]));
      scan = r;
    } catch (e) {
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function adopt() {
    busy = true;
    failure = null;
    try {
      const records = await adoptApps(device, chosen);
      done = t("apps.adopted", { n: records.length });
      scan = null;
    } catch (e) {
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }

  function expiryText(iso: string): string {
    const d = daysLeft(iso);
    if (d < 0) return t("apps.expired");
    if (d === 0) return t("apps.expiresToday");
    return t("apps.expiresIn", { n: d });
  }
</script>

<section class="card found">
  <h2>{t("apps.findTitle")}</h2>
  <p class="muted">{t("apps.findIntro")}</p>

  {#if scan}
    {#if scan.found.length === 0}
      <p>{t("apps.foundNone")}</p>
    {:else}
      <ul>
        {#each scan.found as f (f.bundleId)}
          <li class:off={!usable(f)}>
            <label>
              <input type="checkbox" bind:checked={picked[f.bundleId]} disabled={busy || !usable(f)} />
              <span class="meta">
                <strong>{f.name}</strong>
                <span class="muted">
                  {f.version ? `${f.version} · ` : ""}{f.bundleId}{f.identifiers.length > 1
                    ? ` · ${t("apps.foundExtensions", { n: f.identifiers.length - 1 })}`
                    : ""}
                </span>
                <span class="muted">{t("apps.foundTeam", { team: f.teamName || f.teamId, id: f.teamId, email: f.appleId ?? "" })}</span>
                <span class:warn={daysLeft(f.expires) <= 2} class:bad={daysLeft(f.expires) < 0}>{expiryText(f.expires)}</span>
                {#if f.live === null}
                  <span class="muted small">{t("apps.foundUnchecked")}</span>
                {:else if f.live.length === 0}
                  <span class="bad small">{t("apps.foundRevoked")}</span>
                {/if}
              </span>
            </label>
          </li>
        {/each}
      </ul>
    {/if}
    {#each scan.otherTeams as team (team.teamId)}
      <p class="muted small">{t("apps.otherTeam", { team: team.teamName || team.teamId, id: team.teamId, apps: team.apps.join("、") })}</p>
    {/each}
    <div class="actions">
      {#if scan.found.length}
        <button class="button" type="button" disabled={busy || chosen.length === 0} onclick={adopt}>
          {t("apps.adopt", { n: chosen.length })}
        </button>
      {/if}
      <button class="button secondary" type="button" disabled={busy} onclick={() => (scan = null)}>{t("apps.closeFind")}</button>
    </div>
  {:else}
    <div class="actions">
      <button class="button secondary" type="button" disabled={disabled || busy || !connectionReady()} onclick={find}>
        {busy ? t("apps.finding") : t("apps.find")}
      </button>
    </div>
  {/if}
  {#if done}<p class="ok">{done}</p>{/if}
  {#if failure}<p class="bad">{failure}</p>{/if}
</section>

<style>
  .found {
    display: grid;
    gap: 12px;
  }

  h2,
  p {
    margin: 0;
  }

  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }

  li {
    padding: 10px 12px;
    border: 1px solid var(--separator);
    border-radius: 12px;
  }

  li.off {
    opacity: 0.75;
  }

  label {
    display: flex;
    gap: 12px;
    align-items: flex-start;
  }

  input[type="checkbox"] {
    margin-top: 4px;
    width: 20px;
    height: 20px;
    flex: none;
  }

  .meta {
    display: grid;
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .small {
    font-size: 0.85rem;
  }

  .ok {
    color: var(--success);
  }

  .warn {
    color: var(--warning);
  }

  .bad {
    color: var(--danger);
  }
</style>
