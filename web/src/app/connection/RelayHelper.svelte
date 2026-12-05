<script lang="ts">
  // How to run a relay (WISPProxy, or the Swift one on an iPad), for what
  // it does for the page (purpose) and whom it serves (target): a download
  // on Windows, a command line on Linux and macOS, the Swift source with its
  // first two settings set. The rest (--out full, --ice) is by hand. For the
  // device it runs on (self), also how the App it runs in keeps it going
  // (keepalive): iSH only so far, each iOS App needing its own way.
  import { untrack } from "svelte";
  import { copyText } from "../../lib/copy";
  import { t } from "../../lib/i18n";
  import {
    relayArgs,
    swiftWithSettings,
    unixCommand,
    windowsAsset,
    type Keepalive,
    type RelayPurpose,
    type RelayTarget,
  } from "../../lib/relay-command";
  import { SITE_URL } from "../../lib/site";

  let { purpose: initialPurpose = "sign" }: { purpose?: RelayPurpose } = $props();

  type Os = "windows" | "unix" | "swift";
  const OS_KEY = "siw.relay.os";
  let purpose = $state<RelayPurpose>(untrack(() => initialPurpose));
  let target = $state<RelayTarget>("lan");
  let keepalive = $state<Keepalive>("ish");
  /** Keep the page's IPAs (lib/ipa-storage.ts): off on a computer, on in Swift Playgrounds. */
  let storeOn = $state<Record<"unix" | "swift", boolean>>({ unix: false, swift: true });
  let os = $state<Os>((localStorage.getItem(OS_KEY) as Os | null) ?? (/Windows/.test(navigator.userAgent) ? "windows" : "unix"));
  $effect(() => localStorage.setItem(OS_KEY, os));

  const SITE = SITE_URL.replace(/\/$/, "");
  const command = $derived(unixCommand(SITE, purpose, target, target === "self" ? keepalive : "none", storeOn.unix));
  const windowsCommand = $derived(["wispproxy-lite-windows-x86_64.exe", ...relayArgs(purpose, target)].join(" "));
  let copied = $state<string | null>(null);

  let swiftSource = $state<string | null>(null);
  let swiftFailed = $state(false);
  $effect(() => {
    if (os !== "swift" || swiftSource !== null) return;
    untrack(() => {
      swiftFailed = false;
      fetch(`${SITE}/wisp-relay.swift`)
        .then((r) => (r.ok ? r.text() : Promise.reject(new Error(String(r.status)))))
        .then((text) => (swiftSource = text))
        .catch(() => (swiftFailed = true));
    });
  });
  const swiftText = $derived(swiftSource === null ? "" : swiftWithSettings(swiftSource, purpose, target, storeOn.swift));

  async function copy(text: string, key: string, ev: Event) {
    const field = (ev.currentTarget as HTMLElement).closest(".copyable")?.querySelector("input, textarea") as
      | HTMLInputElement
      | HTMLTextAreaElement
      | null;
    await copyText(text, field);
    copied = key;
    setTimeout(() => (copied = copied === key ? null : copied), 2000);
  }
</script>

<div class="helper">
  <div class="choices">
    <fieldset class="segmented">
      <legend>{t("relay.purpose")}</legend>
      {#each [["sign", "relay.purpose.sign"], ["pair", "relay.purpose.pair"]] as const as [value, key] (value)}
        <label><input type="radio" name="relay-purpose" {value} bind:group={purpose} /><span>{t(key)}</span></label>
      {/each}
    </fieldset>
    <fieldset class="segmented">
      <legend>{t("relay.target")}</legend>
      {#each [["lan", "relay.target.lan"], ["self", "relay.target.self"]] as const as [value, key] (value)}
        <label><input type="radio" name="relay-target" {value} bind:group={target} /><span>{t(key)}</span></label>
      {/each}
    </fieldset>
  </div>

  <fieldset class="segmented">
    <legend class="visually-hidden">{t("pair.helper.os")}</legend>
    {#each [["windows", "Windows"], ["unix", "Linux / macOS"], ["swift", "iPad"]] as const as [value, label] (value)}
      <label><input type="radio" name="relay-os" {value} bind:group={os} /><span>{label}</span></label>
    {/each}
  </fieldset>

  {#if os === "windows"}
    <div class="actions">
      <a class="button" href={windowsAsset(purpose)}>{t("pair.helper.download")}</a>
    </div>
    <small class="muted">{t("pair.windowsHint")}</small>
    {#if target === "self"}
      <small class="muted">{t("relay.windows.self", { cmd: windowsCommand })}</small>
    {/if}
  {:else if os === "unix"}
    {#if target === "self"}
      <fieldset class="segmented keepalive">
        <legend>{t("relay.keepalive")}</legend>
        {#each [["ish", "relay.keepalive.ish"], ["none", "relay.keepalive.none"]] as const as [value, key] (value)}
          <label><input type="radio" name="relay-keepalive" {value} bind:group={keepalive} /><span>{t(key)}</span></label>
        {/each}
      </fieldset>
      <small class="muted">{t(keepalive === "ish" ? "relay.keepalive.ishHint" : "relay.keepalive.noneHint")}</small>
    {/if}
    {#if purpose === "sign"}
      <label class="check">
        <input type="checkbox" bind:checked={storeOn.unix} />
        <span>{t("relay.store")}</span>
      </label>
      {#if storeOn.unix}<small class="muted">{t("relay.storeUnix")}</small>{/if}
    {/if}
    <div class="copyable row">
      <input class="mono" type="text" readonly value={command} aria-label={t("pair.helper.unix")} />
      <button class="button secondary small" type="button" onclick={(e) => copy(command, "unix", e)}>
        {copied === "unix" ? t("pair.copied") : t("pair.copy")}
      </button>
    </div>
    <small class="muted">{t("pair.step1Hint")}</small>
    {#if target === "self"}<small class="muted">{t("relay.unix.self")}</small>{/if}
  {:else}
    <p class="muted small">{t("pair.swift.intro")}</p>
    {#if purpose === "sign"}
      <label class="check">
        <input type="checkbox" bind:checked={storeOn.swift} />
        <span>{t("relay.store")}</span>
      </label>
      {#if storeOn.swift}<small class="muted">{t("relay.storeSwift")}</small>{/if}
    {/if}
    <div class="copyable">
      <textarea class="mono code-box" readonly aria-label="wisp-relay.swift" value={swiftSource !== null ? swiftText : swiftFailed ? "" : t("pair.swift.loading")}></textarea>
      <div class="actions">
        <button class="button secondary small" type="button" disabled={!swiftSource} onclick={(e) => copy(swiftText, "swift", e)}>
          {copied === "swift" ? t("pair.copied") : t("pair.swift.copy")}
        </button>
        <a class="button secondary small" href={`${SITE}/wisp-relay.swift`} target="_blank" rel="noopener">wisp-relay.swift</a>
      </div>
    </div>
    {#if swiftFailed}<p class="warn">{t("pair.swift.failed")}</p>{/if}
  {/if}
  <small class="muted">
    <a href="https://github.com/sideinstall/WISPProxy" target="_blank" rel="noopener">{t("pair.helperSource")}</a>
  </small>
</div>

<style>
  .helper,
  .copyable {
    display: grid;
    gap: 8px;
  }

  .choices {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 8px;
  }

  .choices legend,
  .keepalive legend {
    font-weight: 600;
    font-size: 0.85rem;
    padding: 0 0 4px;
  }

  .choices .segmented {
    padding-top: 2px;
  }

  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 8px;
    align-items: center;
  }

  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.85rem;
  }

  .code-box {
    width: 100%;
    min-height: 160px;
    resize: vertical;
  }

  input[type="text"],
  textarea {
    width: 100%;
    min-height: var(--tap);
    padding: 8px 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  small,
  .small {
    font-size: 0.85rem;
  }

  .button.small {
    min-height: var(--tap);
    padding: 0 14px;
  }

  p {
    margin: 0;
  }

  .warn {
    color: var(--warning);
  }
</style>
