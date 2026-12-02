<script lang="ts">
  // The iPhones this app can install to, and adding one: Wireless Pair
  // (Pair.svelte, iOS 27 and later) or Import Pair (ImportPair.svelte, a
  // pairing file from another tool); then the Apple IDs that sign the apps
  // (AppleIds.svelte).
  import { errorText } from "../engine-client";
  import type { DeviceInfo } from "../engine-client/protocol";
  import { t } from "../lib/i18n";
  import { app, saveState } from "../state/app-state.svelte";
  import { thisIos, WIRELESS_PAIRING_IOS } from "../lib/ios-version";
  import type { DeviceRecord } from "../state/types";
  import { connectDevice, currentApple, removeDevice, setDeviceApple } from "./actions";
  import AppleIds from "./AppleIds.svelte";
  import HostPicker from "./HostPicker.svelte";
  import ImportPair from "./ImportPair.svelte";
  import Pair from "./Pair.svelte";

  const s = $derived(app.state);
  const devices = $derived(s?.devices ?? []);
  let infos = $state<Record<string, DeviceInfo>>({});
  let errors = $state<Record<string, string>>({});
  let testing = $state<string | null>(null);
  // This iPhone's iOS, if the browser says: before 27 there's no wireless
  // pairing, so Import Pair is the one to show.
  const ios = thisIos();
  const oldIos = ios !== null && ios < WIRELESS_PAIRING_IOS;
  // "?pair": a pairing relay's QR code opens pairing directly.
  const opened = /[?&]pair\b/.test(location.hash);
  let adding = $state<"pair" | "import">(opened || !oldIos ? "pair" : "import");
  // The add card is open: by default only when there's no iPhone yet.
  let addOpen = $state(opened || /[?&]add\b/.test(location.hash));
  // A QR code scanned while this page is already open (the relay restarted,
  // with a new link) only changes the hash: start pairing over with it.
  let pairRun = $state(0);
  $effect(() => {
    const onHash = () => {
      if (!/[?&]pair\b/.test(location.hash)) return;
      adding = "pair";
      addOpen = true;
      pairRun++;
      addCard?.scrollIntoView({ block: "start", behavior: "smooth" });
    };
    addEventListener("hashchange", onHash);
    return () => removeEventListener("hashchange", onHash);
  });

  // Settings › Connection's last step ("Go to Add Device") lands here.
  let addCard = $state<HTMLElement>();
  $effect(() => {
    if (addCard && /[?&](add|pair)\b/.test(location.hash)) addCard.scrollIntoView({ block: "start", behavior: "smooth" });
    else if (/[?&]apple\b/.test(location.hash)) document.getElementById("apple-ids")?.scrollIntoView({ block: "start", behavior: "smooth" });
  });

  async function test(d: DeviceRecord) {
    testing = d.id;
    delete errors[d.id];
    delete infos[d.id];
    try {
      infos[d.id] = await connectDevice(d);
    } catch (e) {
      errors[d.id] = errorText(e);
    } finally {
      testing = null;
    }
  }

  async function makeCurrent(d: DeviceRecord) {
    if (!s) return;
    s.currentDeviceId = d.id;
    await saveState();
  }

  async function setHost(d: DeviceRecord, host: string) {
    if (d.host === host.trim()) return;
    d.host = host.trim();
    // An address typed or picked by hand: no longer follows the connection.
    delete d.thisDevice;
    delete infos[d.id];
    await saveState();
  }

  async function setThisDevice(d: DeviceRecord, on: boolean) {
    if (on) d.thisDevice = true;
    else delete d.thisDevice;
    delete infos[d.id];
    await saveState();
  }

  async function remove(d: DeviceRecord) {
    if (!confirm(t("devices.removeConfirm", { name: d.name }))) return;
    await removeDevice(d.id);
  }

</script>

<div class="page-devices">
  {#if devices.length}
    <ul class="list">
      {#each devices as d (d.id)}
        <li class="card device">
          <div class="row">
            <label class="current">
              <input type="radio" name="current" checked={s?.currentDeviceId === d.id} onchange={() => makeCurrent(d)} />
              <span><strong>{d.name}</strong> <span class="muted">{d.model}</span></span>
            </label>
          </div>
          <HostPicker
            value={d.host}
            device={d}
            label={t("devices.host")}
            hint={d.thisDevice ? t("devices.hostThisDevice", { port: d.pairingPort }) : t("devices.hostHint", { port: d.pairingPort })}
            disabled={testing !== null}
            onchange={(h) => setHost(d, h)}
          />
          <label class="check">
            <input type="checkbox" checked={!!d.thisDevice} disabled={testing !== null} onchange={(e) => setThisDevice(d, (e.currentTarget as HTMLInputElement).checked)} />
            <span>{t("devices.thisDevice")}</span>
          </label>
          {#if (s?.appleAccounts.length ?? 0) > 0}
            {@const fallback = currentApple()}
            <label class="apple-pick">
              <span>{t("devices.appleId")}</span>
              <select value={d.appleId && s?.appleAccounts.some((a) => a.email === d.appleId) ? d.appleId : ""} onchange={(e) => setDeviceApple(d, (e.currentTarget as HTMLSelectElement).value)}>
                <option value="">{t("devices.appleDefault", { email: fallback?.email ?? "?" })}</option>
                {#each s?.appleAccounts ?? [] as a (a.email)}
                  <option value={a.email}>{a.name ? `${a.name} (${a.email})` : a.email}</option>
                {/each}
              </select>
            </label>
          {/if}
          {#if infos[d.id]}
            <p class="ok">
              {t("devices.connected", {
                os: infos[d.id].osVersion ?? "?",
                n: infos[d.id].serviceCount,
              })}
            </p>
          {/if}
          {#if errors[d.id]}<p class="bad">{errors[d.id]}</p>{/if}
          <div class="actions">
            <button class="button small" type="button" disabled={testing !== null || !d.host} onclick={() => test(d)}>
              {testing === d.id ? t("devices.testing") : t("devices.test")}
            </button>
            <button class="button secondary small" type="button" onclick={() => remove(d)}>{t("devices.remove")}</button>
          </div>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="muted intro">{t("devices.none")}</p>
  {/if}

  <section class="card add" bind:this={addCard}>
    <h2>{t("devices.add")}</h2>
    {#if !addOpen && devices.length}
      <div class="actions">
        <button class="button secondary" type="button" onclick={() => (addOpen = true)}>{t("devices.addOpen")}</button>
      </div>
    {:else}
      <fieldset class="segmented">
        <legend class="visually-hidden">{t("devices.add")}</legend>
        <label>
          <input type="radio" name="add-how" value="pair" bind:group={adding} />
          <span>{t("devices.addPair")}</span>
        </label>
        <label>
          <input type="radio" name="add-how" value="import" bind:group={adding} />
          <span>{t("devices.addImport")}</span>
        </label>
      </fieldset>
      {#if adding === "pair"}
        <p class="muted small" class:warn={oldIos}>
          {oldIos ? t("devices.pairNeedsIos", { v: ios ?? "?" }) : ios === null ? t("devices.pairIosUnknown") : t("devices.pairIosOk", { v: ios })}
        </p>
      {:else}
        <ImportPair {ios} onDone={() => (addOpen = false)} />
      {/if}
    {/if}
  </section>

  {#if addOpen || !devices.length}
    {#if adding === "pair"}
      {#key pairRun}
        <Pair onPaired={() => (addOpen = false)} />
      {/key}
    {/if}
  {/if}

  <!-- "?apple": the Apps page's setup list sends people here to add one. -->
  <AppleIds openAdd={/[?&]apple\b/.test(location.hash) && !s?.appleAccounts.length} />
</div>

<style>
  .check {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: var(--tap);
  }

  .check input {
    width: 22px;
    height: 22px;
  }

  .page-devices {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  h2,
  p {
    margin: 0;
  }

  .intro {
    margin: 0 4px;
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 12px;
  }

  .device,
  .add {
    display: grid;
    gap: 10px;
  }

  label {
    display: grid;
    gap: 6px;
  }

  label > span {
    font-weight: 600;
    font-size: 0.9rem;
  }

  .current {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: var(--tap);
  }

  .current input {
    width: 22px;
    height: 22px;
  }

  .current span {
    font-weight: 400;
  }

  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .button.small {
    min-height: 36px;
    padding: 0 12px;
  }

  .ok {
    color: var(--success);
  }

  .warn {
    color: var(--warning);
  }

  .small {
    font-size: 0.88rem;
  }

  .bad {
    color: var(--danger);
  }

  .apple-pick {
    display: grid;
    gap: 6px;
  }

  .apple-pick > span {
    font-weight: 600;
    font-size: 0.9rem;
  }

  .apple-pick select {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }
</style>
