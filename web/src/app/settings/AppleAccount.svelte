<script lang="ts">
  // Settings › Apple ID: sign in (two-factor through SecondFactor.svelte),
  // the team, the development certificate, sign out.
  import { engine, EngineCallError, errorText } from "../../engine-client";
  import type { AppleCertificate, AppleTeam } from "../../engine-client/protocol";
  import { t } from "../../lib/i18n";
  import { app, saveState } from "../../state/app-state.svelte";
  import { chooseTeam, connectionReady, signIn, signOut } from "../actions";

  const a = $derived(app.state?.apple ?? null);
  let email = $state("");
  let password = $state("");
  let busy = $state(false);
  let failure = $state<string | null>(null);
  let teams = $state<AppleTeam[]>([]);
  let certs = $state<AppleCertificate[] | null>(null);

  async function submit() {
    busy = true;
    failure = null;
    try {
      teams = await signIn(email.trim(), password);
      password = "";
    } catch (e) {
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }

  /** A failed call still hands back the latest Apple state: keep it. */
  async function keep(e: unknown) {
    if (a && e instanceof EngineCallError && e.appleState) {
      a.engineState = e.appleState;
      await saveState();
    }
  }

  async function loadCertificates() {
    if (!a) return;
    busy = true;
    failure = null;
    try {
      const r = await engine.call("appleCertificates", { state: a.engineState, teamId: a.teamId });
      a.engineState = r.state;
      certs = r.certificates;
      await saveState();
    } catch (e) {
      await keep(e);
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function revoke(c: AppleCertificate) {
    if (!a || !confirm(t("apple.revokeConfirm", { name: c.machine_name || c.name }))) return;
    busy = true;
    try {
      a.engineState = await engine.call("appleRevokeCertificate", { state: a.engineState, teamId: a.teamId, serial: c.serial });
      if (a.certificate?.serial.toLowerCase() === c.serial.toLowerCase()) a.certificate = null;
      await saveState();
      await loadCertificates();
    } catch (e) {
      await keep(e);
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="card">
  <h2>{t("apple.title")}</h2>
  {#if a}
    <p><strong>{a.name || a.email}</strong> <span class="muted">{a.email}</span></p>
    <p class="muted">
      {t("apple.team", { name: a.teamName, id: a.teamId })}{a.freeAccount ? ` · ${t("apple.free")}` : ""}
    </p>
    {#if teams.length > 1}
      <label>
        <span>{t("apple.chooseTeam")}</span>
        <select value={a.teamId} onchange={(e) => {
          const team = teams.find((x) => x.id === (e.currentTarget as HTMLSelectElement).value);
          if (team) chooseTeam(team);
        }}>
          {#each teams as team (team.id)}
            <option value={team.id}>{team.name} ({team.id})</option>
          {/each}
        </select>
      </label>
    {/if}
    {#if a.certificate}
      <p class="muted">{t("apple.cert", { serial: a.certificate.serial, expires: a.certificate.expires.slice(0, 10) })}</p>
    {:else}
      <p class="muted">{t("apple.noCert")}</p>
    {/if}
    <div class="actions">
      <button class="button secondary" type="button" disabled={busy || !connectionReady()} onclick={loadCertificates}>
        {t("apple.certificates")}
      </button>
      <button class="button secondary" type="button" disabled={busy} onclick={signOut}>{t("apple.signOut")}</button>
    </div>
    {#if certs}
      <ul class="certs">
        {#each certs as c (c.serial)}
          <li>
            <span>{c.machine_name || c.name} <span class="muted">{c.serial} · {c.expires?.slice(0, 10) ?? "?"}</span></span>
            <button class="button secondary small" type="button" disabled={busy} onclick={() => revoke(c)}>{t("apple.revoke")}</button>
          </li>
        {/each}
        {#if certs.length === 0}<li class="muted">{t("apple.noCerts")}</li>{/if}
      </ul>
    {/if}
  {:else}
    <p class="muted">{t("apple.intro")}</p>
    <form onsubmit={(e) => { e.preventDefault(); submit(); }}>
      <label>
        <span>{t("apple.email")}</span>
        <input type="email" bind:value={email} autocomplete="username" required />
      </label>
      <label>
        <span>{t("apple.password")}</span>
        <input type="password" bind:value={password} autocomplete="current-password" required />
      </label>
      <button class="button" type="submit" disabled={busy || !connectionReady() || !email || !password}>
        {busy ? t("apple.signingIn") : t("apple.signIn")}
      </button>
      {#if !connectionReady()}<p class="warn">{t("apple.needConnection")}</p>{/if}
      <p class="muted small">{t("apple.privacy")}</p>
    </form>
  {/if}
  {#if failure}<p class="bad">{failure}</p>{/if}
</section>

<style>
  section,
  form {
    display: grid;
    gap: 12px;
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

  input,
  select {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .certs {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 8px;
  }

  .certs li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
    overflow-wrap: anywhere;
  }

  .button.small {
    min-height: 36px;
    padding: 0 12px;
  }

  .small {
    font-size: 0.85rem;
  }

  .warn {
    color: var(--warning);
  }

  .bad {
    color: var(--danger);
  }
</style>
