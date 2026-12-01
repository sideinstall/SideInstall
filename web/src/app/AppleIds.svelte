<script lang="ts">
  // Devices › Apple ID: the Apple IDs signed in here, as a list (like
  // iLoader's). New installs use the current one; a refresh uses the one that
  // signed the app. Add one (two-factor through SecondFactor.svelte), switch,
  // pick a team, look at and revoke certificates, sign out.
  import { engine, EngineCallError, errorText } from "../engine-client";
  import type { AppleCertificate, AppleTeam } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import { app, saveState } from "../state/app-state.svelte";
  import { sameAppleId } from "../state/store";
  import type { AppleRecord } from "../state/types";
  import { chooseTeam, connectionReady, currentApple, signIn, signOut, useAppleId } from "./actions";

  let { openAdd = false }: { openAdd?: boolean } = $props();

  const accounts = $derived(app.state?.appleAccounts ?? []);
  const current = $derived(app.state ? currentApple() : null);
  // svelte-ignore state_referenced_locally
  let adding = $state(openAdd);
  let email = $state("");
  let password = $state("");
  let busy = $state(false);
  let failure = $state<string | null>(null);
  /** Teams from the last sign-in, for the account that just signed in. */
  let teams = $state<{ email: string; list: AppleTeam[] } | null>(null);
  /** Certificates shown, per account. */
  let certs = $state<Record<string, AppleCertificate[]>>({});

  function startAdd(prefill = "") {
    email = prefill;
    password = "";
    failure = null;
    adding = true;
  }

  async function submit() {
    busy = true;
    failure = null;
    try {
      const signedIn = email.trim();
      const list = await signIn(signedIn, password);
      teams = list.length > 1 ? { email: signedIn, list } : null;
      password = "";
      adding = false;
    } catch (e) {
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }

  /** A failed call still hands back the latest Apple state: keep it. */
  async function keep(a: AppleRecord, e: unknown) {
    if (e instanceof EngineCallError && e.appleState) {
      a.engineState = e.appleState;
      await saveState();
    }
  }

  async function loadCertificates(a: AppleRecord) {
    busy = true;
    failure = null;
    try {
      const r = await engine.call("appleCertificates", { state: a.engineState, teamId: a.teamId });
      a.engineState = r.state;
      certs = { ...certs, [a.email]: r.certificates };
      await saveState();
    } catch (e) {
      await keep(a, e);
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function revoke(a: AppleRecord, c: AppleCertificate) {
    if (!confirm(t("apple.revokeConfirm", { name: c.machine_name || c.name }))) return;
    busy = true;
    try {
      a.engineState = await engine.call("appleRevokeCertificate", { state: a.engineState, teamId: a.teamId, serial: c.serial });
      if (a.certificate?.serial.toLowerCase() === c.serial.toLowerCase()) a.certificate = null;
      await saveState();
      await loadCertificates(a);
    } catch (e) {
      await keep(a, e);
      failure = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function remove(a: AppleRecord) {
    if (!confirm(t("apple.removeConfirm", { email: a.email }))) return;
    busy = true;
    try {
      await signOut(a.email);
      if (teams && sameAppleId(teams.email, a.email)) teams = null;
    } finally {
      busy = false;
    }
  }
</script>

<section class="card apple" id="apple-ids">
  <h2>{t("apple.title")}</h2>
  <p class="muted">{accounts.length ? t("apple.listIntro") : t("apple.intro")}</p>

  {#if accounts.length}
    <ul class="accounts">
      {#each accounts as a (a.email)}
        {@const isCurrent = !!current && sameAppleId(current.email, a.email)}
        <li class:current={isCurrent}>
          <div class="head">
            <label class="pick">
              <input type="radio" name="apple-current" checked={isCurrent} disabled={busy} onchange={() => useAppleId(a.email)} />
              <span>
                <strong>{a.name || a.email}</strong>
                {#if a.name}<span class="muted">{a.email}</span>{/if}
              </span>
            </label>
            {#if isCurrent}<span class="badge">{t("apple.current")}</span>{/if}
          </div>
          <p class="muted">
            {t("apple.team", { name: a.teamName, id: a.teamId })} · {a.freeAccount ? t("apple.free") : t("apple.paid")}
          </p>
          {#if teams && sameAppleId(teams.email, a.email)}
            <label>
              <span>{t("apple.chooseTeam")}</span>
              <select
                value={a.teamId}
                onchange={(e) => {
                  const team = teams?.list.find((x) => x.id === (e.currentTarget as HTMLSelectElement).value);
                  if (team) chooseTeam(a.email, team);
                }}
              >
                {#each teams.list as team (team.id)}
                  <option value={team.id}>{team.name} ({team.id})</option>
                {/each}
              </select>
            </label>
          {/if}
          <p class="muted">
            {a.certificate
              ? t("apple.cert", { serial: a.certificate.serial, expires: a.certificate.expires.slice(0, 10) })
              : t("apple.noCert")}
          </p>
          <div class="actions">
            <button class="button secondary small" type="button" disabled={busy || !connectionReady()} onclick={() => loadCertificates(a)}>
              {t("apple.certificates")}
            </button>
            <button class="button secondary small" type="button" disabled={busy} onclick={() => startAdd(a.email)}>{t("apple.reSignIn")}</button>
            <button class="button secondary small" type="button" disabled={busy} onclick={() => remove(a)}>{t("apple.signOut")}</button>
          </div>
          {#if certs[a.email]}
            <ul class="certs">
              {#each certs[a.email] as c (c.serial)}
                <li>
                  <span>{c.machine_name || c.name} <span class="muted">{c.serial} · {c.expires?.slice(0, 10) ?? "?"}</span></span>
                  <button class="button secondary small" type="button" disabled={busy} onclick={() => revoke(a, c)}>{t("apple.revoke")}</button>
                </li>
              {/each}
              {#if certs[a.email].length === 0}<li class="muted">{t("apple.noCerts")}</li>{/if}
            </ul>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  {#if adding}
    <form onsubmit={(e) => { e.preventDefault(); submit(); }}>
      <label>
        <span>{t("apple.email")}</span>
        <input type="email" bind:value={email} autocomplete="username" required />
      </label>
      <label>
        <span>{t("apple.password")}</span>
        <input type="password" bind:value={password} autocomplete="current-password" required />
      </label>
      <div class="actions">
        <button class="button" type="submit" disabled={busy || !connectionReady() || !email || !password}>
          {busy ? t("apple.signingIn") : t("apple.signIn")}
        </button>
        {#if accounts.length}
          <button class="button secondary" type="button" disabled={busy} onclick={() => (adding = false)}>{t("apple.cancelAdd")}</button>
        {/if}
      </div>
      {#if !connectionReady()}<p class="warn">{t("apple.needConnection")}</p>{/if}
      <p class="muted small">{t("apple.privacy")}</p>
    </form>
  {:else}
    <div class="actions">
      <button class="button" class:secondary={accounts.length > 0} type="button" disabled={busy} onclick={() => startAdd()}>
        {t("apple.add")}
      </button>
    </div>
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

  input[type="email"],
  input[type="password"],
  select {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  .accounts {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }

  .accounts > li {
    display: grid;
    gap: 8px;
    padding: 12px;
    border: 1px solid var(--separator);
    border-radius: 12px;
  }

  .accounts > li.current {
    border-color: var(--accent, currentColor);
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .pick {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: var(--tap);
  }

  .pick > span {
    display: grid;
    font-weight: 400;
    overflow-wrap: anywhere;
  }

  .badge {
    font-size: 0.8rem;
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--accent, #0a84ff);
    color: #fff;
    white-space: nowrap;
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
