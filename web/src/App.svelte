<script lang="ts">
  import Icon from "./lib/Icon.svelte";
  import { t } from "./lib/i18n";
  import { devNav, href, mainNav, parseRoute, type Route } from "./lib/routes";
  import { engine } from "./engine-client";
  import { app, initAppState, saveState, unlock, unlockWithPasskey } from "./state/app-state.svelte";
  import { keyErrorText } from "./lib/key-errors";
  import { passkeyOutput } from "./lib/passkey";
  import { applyConnection } from "./app/actions";
  import Apps from "./app/Apps.svelte";
  import Devices from "./app/Devices.svelte";
  import Install from "./app/Install.svelte";
  import Lab from "./app/Lab.svelte";
  import SecondFactor from "./app/SecondFactor.svelte";
  import StallBanner from "./app/StallBanner.svelte";
  import RtcAnswerBanner from "./app/RtcAnswerBanner.svelte";
  import Settings from "./app/Settings.svelte";
  import Sources from "./app/Sources.svelte";

  let route = $state<Route>(parseRoute(location.hash));
  let passphrase = $state("");
  let unlockError = $state<string | null>(null);

  void initAppState();

  // The worker needs the connection settings; send them again whenever they
  // change (node state excluded: the worker produced it).
  const connectionKey = $derived.by(() => {
    const c = app.state?.connection;
    if (!c) return "";
    return JSON.stringify({ ...c, tailscale: { ...c.tailscale, nodeState: undefined } });
  });
  $effect(() => {
    if (connectionKey) void applyConnection();
  });

  // tailscale-web's node state (holds the node key) is kept in StateV1.
  $effect(() =>
    engine.onTailscale((e) => {
      if (e.nodeState && app.state) {
        app.state.connection.tailscale.nodeState = e.nodeState;
        void saveState();
      }
    }),
  );

  async function submitUnlock() {
    unlockError = null;
    try {
      await unlock(passphrase);
      passphrase = "";
    } catch (e) {
      unlockError = keyErrorText(e);
    }
  }

  // Straight from the tap: WebAuthn needs the user's gesture.
  async function passkeyUnlock() {
    unlockError = null;
    try {
      await unlockWithPasskey(passkeyOutput);
    } catch (e) {
      unlockError = keyErrorText(e);
    }
  }

  $effect(() => {
    const onHash = () => (route = parseRoute(location.hash));
    addEventListener("hashchange", onHash);
    return () => removeEventListener("hashchange", onHash);
  });

  const current = $derived([...mainNav, ...devNav].find((n) => n.id === route)!);
  // A dev page counts as part of Settings for the phone tab bar.
  const tabRoute = $derived<Route>(devNav.some((n) => n.id === route) ? "settings" : route);
</script>

<SecondFactor />

<div class="shell">
  <nav class="sidebar" aria-label={t("app.name")}>
    <div class="brand">{t("app.name")}</div>
    <ul>
      {#each mainNav as item (item.id)}
        <li>
          <a href={href(item.id)} aria-current={route === item.id ? "page" : undefined}>
            <Icon name={item.icon} size={22} />
            <span>{t(item.label)}</span>
          </a>
        </li>
      {/each}
    </ul>
    <div class="section">{t("nav.dev")}</div>
    <ul>
      {#each devNav as item (item.id)}
        <li>
          <a href={href(item.id)} aria-current={route === item.id ? "page" : undefined}>
            <Icon name={item.icon} size={22} />
            <span>{t(item.label)}</span>
          </a>
        </li>
      {/each}
    </ul>
  </nav>

  <main class="content">
    <header class="topbar">
      <h1>{t(current.label)}</h1>
    </header>
    <div class="page">
      {#if app.state}<StallBanner /><RtcAnswerBanner />{/if}
      {#if app.status === "loading"}
        <p class="muted">{t("app.loading")}</p>
      {:else if app.status === "locked"}
        <form class="card unlock" onsubmit={(e) => { e.preventDefault(); submitUnlock(); }}>
          <h2>{t("vault.locked")}</h2>
          <p class="muted">{t("vault.lockedHint")}</p>
          {#if app.methods.passkeys.length}
            <button class="button" type="button" onclick={passkeyUnlock}>{t("vault.unlockPasskey")}</button>
          {/if}
          {#if app.methods.passphrase}
            <input type="password" bind:value={passphrase} autocomplete="current-password" placeholder={t("vault.passphrase")} />
            <button class="button" class:secondary={app.methods.passkeys.length > 0} type="submit" disabled={!passphrase}>
              {t("vault.unlock")}
            </button>
          {/if}
          {#if unlockError}<p class="bad">{unlockError}</p>{/if}
        </form>
      {:else if app.status === "error" && !app.state}
        <p class="bad">{app.error?.message ?? t("app.loadError")}</p>
      {:else if route === "lab"}
        <Lab />
      {:else if route === "apps"}
        <Apps />
      {:else if route === "install"}
        <Install />
      {:else if route === "devices"}
        <Devices />
      {:else if route === "sources"}
        <Sources />
      {:else if route === "settings"}
        <Settings />
      {/if}
    </div>
  </main>

  <nav class="tabbar" aria-label={t("app.name")}>
    {#each mainNav as item (item.id)}
      <a href={href(item.id)} aria-current={tabRoute === item.id ? "page" : undefined}>
        <Icon name={item.icon} size={26} />
        <span>{t(item.label)}</span>
      </a>
    {/each}
  </nav>
</div>

<style>
  .unlock {
    display: grid;
    gap: 12px;
    max-width: 420px;
  }

  .unlock h2,
  .unlock p {
    margin: 0;
  }

  .unlock input {
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  .bad {
    color: var(--danger);
  }

  .shell {
    min-height: 100dvh;
  }

  /* ---------- compact: phone, iPad split views ---------- */
  .sidebar {
    display: none;
  }

  .content {
    padding-left: env(safe-area-inset-left);
    padding-right: env(safe-area-inset-right);
    /* room for the tab bar */
    padding-bottom: calc(64px + env(safe-area-inset-bottom));
  }

  .topbar {
    position: sticky;
    top: 0;
    z-index: 5;
    padding: calc(10px + env(safe-area-inset-top)) 16px 10px;
    background: color-mix(in srgb, var(--bg) 85%, transparent);
    backdrop-filter: saturate(180%) blur(20px);
    -webkit-backdrop-filter: saturate(180%) blur(20px);
  }

  .topbar h1 {
    margin: 0;
    font-size: 1.9rem;
    font-weight: 700;
    letter-spacing: -0.01em;
  }

  .page {
    padding: 8px 16px 24px;
  }

  .tabbar {
    position: fixed;
    inset: auto 0 0 0;
    z-index: 10;
    display: grid;
    grid-template-columns: repeat(5, 1fr);
    padding: 6px env(safe-area-inset-right) env(safe-area-inset-bottom) env(safe-area-inset-left);
    background: color-mix(in srgb, var(--card) 88%, transparent);
    backdrop-filter: saturate(180%) blur(20px);
    -webkit-backdrop-filter: saturate(180%) blur(20px);
    border-top: 0.5px solid var(--separator);
  }

  .tabbar a {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    min-height: var(--tap);
    padding: 2px 0 4px;
    color: var(--text-2);
    text-decoration: none;
    font-size: 0.68rem;
    font-weight: 500;
  }

  .tabbar a[aria-current="page"] {
    color: var(--accent);
  }

  /* ---------- regular: iPad full screen, desktop ---------- */
  @media (min-width: 768px) {
    .shell {
      display: grid;
      grid-template-columns: var(--sidebar-width) 1fr;
    }

    .tabbar {
      display: none;
    }

    .sidebar {
      display: block;
      position: sticky;
      top: 0;
      height: 100dvh;
      overflow-y: auto;
      padding: calc(16px + env(safe-area-inset-top)) 12px 16px calc(12px + env(safe-area-inset-left));
      background: var(--sidebar);
      border-right: 0.5px solid var(--separator);
    }

    .brand {
      padding: 4px 12px 14px;
      font-size: 1.15rem;
      font-weight: 700;
    }

    .section {
      padding: 18px 12px 6px;
      font-size: 0.8rem;
      font-weight: 600;
      color: var(--text-2);
    }

    .sidebar ul {
      margin: 0;
      padding: 0;
      list-style: none;
    }

    .sidebar a {
      display: flex;
      align-items: center;
      gap: 12px;
      min-height: var(--tap);
      padding: 0 12px;
      border-radius: 10px;
      color: var(--text);
      text-decoration: none;
    }

    .sidebar a[aria-current="page"] {
      background: var(--accent);
      color: var(--accent-text);
    }

    .content {
      padding: 0 env(safe-area-inset-right) env(safe-area-inset-bottom) 0;
      min-width: 0;
    }

    .topbar,
    .page {
      padding-left: 32px;
      padding-right: 32px;
    }
  }
</style>
