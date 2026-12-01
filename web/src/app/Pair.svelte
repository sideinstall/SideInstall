<script lang="ts">
  // Get a pairing file: docs/architecture.md section 5.4. A LAN helper
  // (https://github.com/sideinstall/PairingHelper)
  // sends the mDNS announcement and passes the iPhone's connection through;
  // the engine does the pairing itself. Opened from the helper's QR code, the
  // page reaches the helper over WebRTC, straight over the LAN; otherwise over
  // the configured connection (Tailscale, Wisp), by the address typed here.
  import { untrack } from "svelte";
  import { engine, EngineCallError } from "../engine-client";
  import type { PairResult, PairingEvent } from "../engine-client/protocol";
  import { helperLinkAddresses, helperLinkOffer, pickHelper, type RtcOffer } from "../lib/helper-link";
  import { openHelperChannel } from "../lib/helper-rtc";
  import { SITE_URL } from "../lib/site";
  import { formatHostPort, parseHostPort, type HostPort } from "../lib/host-port";
  import { t, type I18nKey } from "../lib/i18n";
  import { PipBoard } from "../lib/pip";
  import { pairingStore } from "../state/pairing.svelte";
  import { app } from "../state/app-state.svelte";
  import { routeFor } from "../worker/tailnet-peers";
  import { addPairedDevice, connectionReady, nodeLabel } from "./actions";
  import HostPicker from "./HostPicker.svelte";

  let { onPaired }: { onPaired?: () => void } = $props();

  const HOST_NAME = "Sideinstall Web";
  /** The helpers' page-side port; "ip:port" in the field picks another. */
  const HELPER_PORT = 50891;
  const DEVICE_PORT = 50890;

  type Stage = "idle" | "connecting" | "advertising" | "device" | "code" | "paired" | "failed";

  const isIpv4 = (s: string) => /^(\d{1,3}\.){3}\d{1,3}$/.test(s);
  // Only non-secret fields are remembered.
  const saved = JSON.parse(localStorage.getItem("siw.pair") ?? "{}") as { helperHost?: string; deviceHost?: string };

  let helperHost = $state(saved.helperHost ?? (isIpv4(location.hostname) ? location.hostname : ""));
  // Opened from the helper's QR code: its addresses, the likeliest one filled in.
  const linked = helperLinkAddresses(location.hash, HELPER_PORT);
  const linkedOffer = helperLinkOffer(location.hash);
  const fromLink: HostPort[] = $state(linked);
  if (linked.length) {
    helperHost = formatHostPort(pickHelper(linked, app.state?.connection.mode, [])!, HELPER_PORT);
    // Not again on reload: from then on the field keeps what's in it.
    history.replaceState(null, "", "#/devices?add");
  }
  // The QR code's WebRTC offer and the helper's addresses, kept for this tab
  // (the helper's run): the link itself is gone after the line above.
  type DirectLink = { offer: RtcOffer; candidates: HostPort[] };
  const RTC_KEY = "siw.pair.rtc";
  if (linkedOffer && linked.length) sessionStorage.setItem(RTC_KEY, JSON.stringify({ offer: linkedOffer, candidates: linked }));
  let direct = $state<DirectLink | null>(JSON.parse(sessionStorage.getItem(RTC_KEY) ?? "null"));
  function dropDirect() {
    direct = null;
    sessionStorage.removeItem(RTC_KEY);
  }
  /** The address to keep for the device after pairing (e.g. its tailnet 100.x); empty = the Wi-Fi IP seen while pairing. */
  let deviceHost = $state(saved.deviceHost ?? "");
  /** How the page reaches the helper, for the status line ("Tailscale exit node iphone171"). */
  let route = $state("");
  let startedAt = $state(0);
  let now = $state(Date.now());
  let failedWhile = $state<Stage>("idle");
  let stage = $state<Stage>("idle");
  let code = $state("");
  let deviceIp = $state("");
  let failure = $state<string | null>(null);
  let result = $state<PairResult | null>(null);
  let pipUnavailable = $state(false);
  let copied = $state(false);
  let video = $state<HTMLVideoElement>();
  let board: PipBoard | undefined;

  // The helper's installer and Swift version are on this site (scripts/publish-site.sh).
  const HELPERS = SITE_URL.replace(/\/$/, "");
  const command = `curl -fsSL ${HELPERS}/helper.sh | sh`;
  const swiftCommand = `curl -fsSLO ${HELPERS}/pair-helper.swift && swift pair-helper.swift`;
  // Binaries are PairingHelper's release assets; helper.sh downloads them.
  const WINDOWS_HELPER = "https://github.com/sideinstall/PairingHelper/releases/latest/download/pair-helper-windows-x86_64.exe";
  const running = $derived(stage !== "idle" && stage !== "paired" && stage !== "failed");
  const helper = $derived(parseHostPort(helperHost, HELPER_PORT));
  const canStart = $derived(!running && (direct ? true : !!helper && connectionReady()));

  $effect(() => {
    localStorage.setItem("siw.pair", JSON.stringify({ helperHost, deviceHost }));
  });

  // Over Tailscale, an address a subnet route covers beats the IPv6 guess
  // (once, and not over something typed meanwhile).
  let refined = false;
  $effect(() => {
    if (refined || !linked.length || app.state?.connection.mode !== "tailscale") return;
    refined = true;
    const guess = untrack(() => helperHost);
    engine
      .call("tailscaleStatus", {})
      .then((st) => {
        const best = pickHelper(linked, "tailscale", st?.subnetRoutes ?? []);
        if (best && helperHost === guess) helperHost = formatHostPort(best, HELPER_PORT);
      })
      .catch(() => {});
  });

  // A ticking clock while connecting, so a slow dial doesn't look like nothing.
  $effect(() => {
    if (!running) return;
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });
  const elapsed = $derived(running ? Math.max(0, Math.round((now - startedAt) / 1000)) : 0);

  function helperLabel(): string {
    if (direct) return formatHostPort(direct.candidates[0], HELPER_PORT);
    return helper ? formatHostPort(helper, HELPER_PORT) : helperHost.trim();
  }

  async function describeRoute(): Promise<string> {
    if (direct) return t("pair.route.webrtc");
    const mode = app.state?.connection.mode;
    if (mode === "tailscale") {
      // A subnet router is what reaches a LAN address; an exit node only
      // carries internet traffic and usually doesn't reach its own LAN.
      const st = await engine.call("tailscaleStatus", {}).catch(() => null);
      const subnet = helper ? routeFor(helper.host, st?.subnetRoutes ?? []) : null;
      if (subnet) return t("pair.route.subnet", { via: subnet.via, prefix: subnet.prefix });
      const exit = st?.exitNodes.find((n) => n.id === st.exitNodeId);
      return exit ? t("pair.route.exitOnly", { exit: nodeLabel(exit) }) : t("pair.route.none");
    }
    return mode === "wisp" ? t("pair.route.wisp") : t("pair.route.dev");
  }

  $effect(() => {
    if (!video) return;
    board = new PipBoard(video);
    board.show({ title: t("pip.ready") });
    return () => board?.exit();
  });

  $effect(() => engine.onPairing(onEvent));

  function onEvent(event: PairingEvent) {
    switch (event.stage) {
      case "advertising":
        stage = "advertising";
        board?.show({
          title: t("pip.advertising.title"),
          steps: [t("pip.path.settings"), t("pip.path.privacy"), t("pip.path.devMode"), t("pip.path.pair", { name: HOST_NAME })],
        });
        break;
      case "device_connected":
        stage = "device";
        deviceIp = event.deviceIp;
        board?.show({ title: t("pip.device.title"), big: t("pip.device.big"), small: t("pip.device.small") });
        break;
      case "code":
        stage = "code";
        code = `${event.code.slice(0, 3)} ${event.code.slice(3)}`;
        board?.show({ title: t("pip.code.title"), big: code, small: t("pip.code.small") });
        break;
      case "paired":
        board?.show({ title: t("pip.paired.title"), big: t("pip.paired.big") });
        break;
    }
  }

  // Straight from the tap: Safari opens the PiP window only during the gesture.
  function start() {
    failure = null;
    result = null;
    code = "";
    deviceIp = "";
    failedWhile = "idle";
    pipUnavailable = !(board?.enter() ?? false);
    startedAt = now = Date.now();
    stage = "connecting";
    board?.show({ title: t("pip.connecting"), big: helperLabel(), small: t("pip.connectingSmall") });
    void describeRoute().then((r) => {
      route = r;
      if (stage === "connecting") board?.show({ title: t("pip.connecting"), big: helperLabel(), small: r });
    });
    void run();
  }

  async function run() {
    try {
      // Over WebRTC the page connects first and hands the channel to the engine.
      const channel = direct ? await openHelperChannel(direct.offer, direct.candidates) : undefined;
      const target = direct ? direct.candidates[0] : helper!;
      const r = await engine.call(
        "pairViaHelper",
        {
          bridgeUrl: "",
          helperHost: target.host,
          helperPort: target.port,
          devicePort: DEVICE_PORT,
          hostName: HOST_NAME,
          channel,
        },
        channel ? [channel] : [],
      );
      result = r;
      stage = "paired";
      const bytes = Uint8Array.from(atob(r.pairingFile), (c) => c.charCodeAt(0));
      pairingStore.current = {
        bytes,
        fileName: fileNameFor(r),
        deviceIp: r.deviceIp,
        deviceName: r.device.name,
        bridgeUrl: "",
      };
      await addPairedDevice(r, deviceHost.trim());
    } catch (e) {
      const err =
        e instanceof EngineCallError
          ? e
          : new EngineCallError({ message: e instanceof Error ? e.message : String(e), code: (e as { code?: string }).code });
      failedWhile = stage;
      stage = "failed";
      failure = describe(err);
      board?.show({ title: t("pip.failed.title"), small: t("pip.failed.small") });
    }
    // Leave the window up a moment so the user sees how it ended.
    setTimeout(() => board?.exit(), 5000);
  }

  function describe(err: EngineCallError): string {
    const known = [
      "refused", "blocked", "timeout", "unreachable", "not_helper", "connection_lost",
      "wrong_code", "rejected", "not_ip",
    ];
    if (err.code === "helper_error") return t("pair.err.helper_error", { message: err.message });
    if (err.code === "rtc_failed") return t("pair.err.rtc_failed", { message: err.message });
    if (err.code && known.includes(err.code)) return t(`pair.err.${err.code}` as I18nKey);
    return t("pair.err.other", { step: err.step ?? "?", message: err.message });
  }

  function fileNameFor(r: PairResult): string {
    const name = r.device.name.replace(/[^\p{L}\p{N}_-]+/gu, "-").replace(/^-+|-+$/g, "") || "iPhone";
    return `${name}-rppairing.plist`;
  }

  function download() {
    const made = pairingStore.current;
    if (!made) return;
    const url = URL.createObjectURL(new Blob([made.bytes as BlobPart], { type: "application/x-plist" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = made.fileName;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 30_000);
  }

  async function copyCommand(ev: Event) {
    // The clipboard API needs a secure context; the dev site on a LAN
    // address isn't one, so fall back to selecting the text.
    try {
      await navigator.clipboard.writeText(command);
    } catch {
      const field = (ev.currentTarget as HTMLElement).parentElement?.querySelector("input");
      field?.select();
      document.execCommand("copy");
    }
    copied = true;
    setTimeout(() => (copied = false), 2000);
  }

  const stageText = $derived.by(() => {
    switch (stage) {
      case "connecting": {
        const target = direct ? direct.candidates[0] : helper;
        return t("pair.stage.connecting", { target: target ? formatHostPort(target, -1) : "?", route: route || "…", s: elapsed });
      }
      case "advertising":
        return t("pair.stage.advertising", { name: HOST_NAME });
      case "device":
        return t("pair.stage.device", { ip: deviceIp });
      case "code":
        return t("pair.stage.code");
      default:
        return "";
    }
  });
</script>

<div class="pair">
  <p class="muted intro">{t("pair.intro")}</p>

  <section class="card step">
    <h2>{t("pair.step1")}</h2>
    <div class="command">
      <input class="mono" type="text" readonly value={command} aria-label={t("pair.step1")} />
      <button class="button secondary small" type="button" onclick={copyCommand}>
        {copied ? t("pair.copied") : t("pair.copy")}
      </button>
    </div>
    <small class="muted">{t("pair.step1Hint")}</small>
    <p class="windows">
      {t("pair.windows")}<a class="mono" href={WINDOWS_HELPER}>pair-helper-windows-x86_64.exe</a>
      <br /><small class="muted">{t("pair.windowsHint")}</small>
    </p>
    <details>
      <summary>{t("pair.otherTitle")}</summary>
      <p class="muted">{t("pair.swiftHint")}</p>
      <input class="mono" type="text" readonly value={swiftCommand} aria-label={t("pair.swiftHint")} />
      <p>
        <a href={`${HELPERS}/helper.sh`} target="_blank" rel="noopener">helper.sh</a> ·
        <a href={`${HELPERS}/pair-helper.swift`} target="_blank" rel="noopener">pair-helper.swift</a> ·
        <a href="https://github.com/sideinstall/PairingHelper" target="_blank" rel="noopener">{t("pair.helperSource")}</a>
      </p>
    </details>
  </section>

  <section class="card step">
    <h2>{t("pair.step2")}</h2>
    {#if direct}
      <div class="direct">
        <p>{t("pair.direct")}</p>
        <p class="mono">{direct.candidates.map((c) => formatHostPort(c, HELPER_PORT)).join(" · ")}</p>
        <small class="muted">{t("pair.directHint")}</small>
        <button class="button secondary small" type="button" disabled={running} onclick={dropDirect}>{t("pair.directOff")}</button>
      </div>
    {:else}
    <label>
      <span>{t("pair.helperHost")}</span>
      <input
        type="text"
        bind:value={helperHost}
        placeholder="192.168.1.23"
        autocomplete="off"
        spellcheck="false"
        disabled={running}
      />
      <small class="muted">{t("pair.helperHint")}</small>
    </label>
    {#if fromLink.length > 1}
      <div class="from-link">
        <small class="muted">{t("pair.fromQr")}</small>
        {#each fromLink as h (formatHostPort(h, -1))}
          {@const text = formatHostPort(h, HELPER_PORT)}
          <button class="button secondary small mono" class:chosen={helperHost === text} type="button" disabled={running} onclick={() => (helperHost = text)}>
            {text}
          </button>
        {/each}
      </div>
    {/if}
    {/if}
    <HostPicker
      value={deviceHost}
      device={{ name: "", model: "" }}
      label={t("pair.deviceHost")}
      hint={t("pair.deviceHostHint")}
      placeholder={t("pair.deviceHostPlaceholder")}
      disabled={running}
      onchange={(h) => (deviceHost = h)}
    />
    {#if !direct && !connectionReady()}
      <p class="warn">{t("pair.needConnection")}</p>
    {/if}
  </section>

  <section class="card step">
    <h2>{t("pair.step3")}</h2>
    <p class="muted">{t("pair.step3Hint")}</p>
    <p class="muted">{t("pair.devMode")}</p>
    <button class="button" type="button" disabled={!canStart} onclick={start}>
      {stage === "failed" ? t("pair.retry") : t("pair.start")}
    </button>

    {#if running}
      <div class="status" aria-live="polite">
        <p>{stageText}</p>
        {#if stage === "code"}
          <p class="code mono">{code}</p>
        {/if}
      </div>
    {/if}
    {#if pipUnavailable && running}
      <p class="warn">{t("pair.noPip")}</p>
    {/if}
    {#if failure}
      <p class="bad" aria-live="polite">{failure}</p>
      {#if failedWhile === "connecting" && direct}
        <p class="muted">{t("pair.hint.direct")}</p>
      {:else if failedWhile === "connecting"}
        <p class="muted">{t("pair.hint.reach", { host: helper?.host ?? "?", route: route || "…" })}</p>
        <p class="muted">{t("pair.hint.capture", { port: helper?.port ?? HELPER_PORT })}</p>
        <code class="mono capture">sudo tcpdump -ni any 'tcp port {helper?.port ?? HELPER_PORT} or udp port 5353'</code>
      {/if}
    {/if}
  </section>

  {#if result}
    <section class="card step" aria-live="polite">
      <h2 class="ok">{t("pair.result", { name: result.device.name, model: result.device.model })}</h2>
      <p class="muted">{t("pair.resultIp", { ip: result.deviceIp })}</p>
      {#if deviceHost.trim() && deviceHost.trim() !== result.deviceIp}
        <p class="muted">{t("pair.resultHost", { host: deviceHost.trim() })}</p>
      {/if}
      <div class="actions">
        <button class="button" type="button" onclick={download}>{t("pair.download")}</button>
        <button class="button secondary" type="button" onclick={() => onPaired?.()}>{t("pair.done")}</button>
      </div>
      <small class="muted">{t("pair.downloadHint")}</small>
    </section>
  {/if}

  <section class="card step">
    <h2>{t("pair.preview")}</h2>
    <!-- The PiP window's picture; it must stay in the page while the window is up. -->
    <video bind:this={video} class="preview" muted playsinline autoplay></video>
  </section>
</div>

<style>
  .pair {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  .intro {
    margin: 0 4px;
  }

  .step {
    display: grid;
    gap: 12px;
  }

  h2 {
    margin: 0;
    font-size: 1.05rem;
  }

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

  input[type="text"] {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
  }

  .windows {
    margin: 4px 0 0;
  }
  .direct {
    display: grid;
    gap: 6px;
    justify-items: start;
  }
  .from-link {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    margin-top: -4px;
  }
  .from-link .chosen {
    outline: 2px solid var(--accent, currentColor);
  }
  .command {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 8px;
    align-items: center;
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.85rem;
  }

  .capture {
    display: block;
    padding: 8px 10px;
    border-radius: 8px;
    background: var(--bg);
    overflow-wrap: anywhere;
    user-select: all;
  }

  small {
    font-size: 0.82rem;
  }

  .button.small {
    min-height: var(--tap);
    padding: 0 14px;
  }

  .status {
    display: grid;
    gap: 8px;
  }

  .code {
    font-size: 2.4rem;
    font-weight: 700;
    letter-spacing: 0.08em;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }

  .preview {
    display: block;
    width: 100%;
    max-width: 420px;
    aspect-ratio: 16 / 9;
    border-radius: 10px;
    background: #000;
  }

  .ok {
    color: var(--success);
  }

  .bad {
    color: var(--danger);
  }

  .warn {
    color: var(--warning);
  }
</style>
