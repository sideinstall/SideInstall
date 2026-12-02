<script lang="ts">
  // Devices › Add an iPhone › Wireless Pair: docs/architecture.md section
  // 5.4. The iPhone (Settings › Privacy & Security › Developer Mode › "Pair
  // with …") connects to a host it finds over mDNS on its own network. Safari
  // can neither send that mDNS nor accept the connection, so something on
  // that network does those two things; the engine does the pairing itself.
  // Three ways:
  // - Another Relay: a Wisp relay on that network just for pairing
  //   (WISPProxy --pairing, or the Swift relay). Its QR code (scanned here,
  //   or by the Camera app) holds its WebRTC link: the page opens a second
  //   Wisp connection to it, beside its own, and pairs as Direct does.
  // - Manual Relay: the user's own setup (an iPhone app that sends UDP, and
  //   socat): the page shows the announcement and the socat line.
  // - Direct: the page's own connection listens and sends the announcement
  //   (a Wisp relay with the socket extension, or Tailscale: worker's
  //   pairDirect).
  // Each way announces in one of two modes (lib/announce-guess.ts): to the
  // mDNS group, or straight to the iPhone's Wi-Fi address. The default is
  // guessed from what the relay says about the connection and the iPhone's
  // address if the page has it (camera, shortcut, typed).
  import { untrack } from "svelte";
  import { engine, EngineCallError } from "../engine-client";
  import type { AnnounceMode, Endpoints, PairResult, PairingEvent, PreparedPairing } from "../engine-client/protocol";
  import { guessAnnounce } from "../lib/announce-guess";
  import { isIpv4, readSelfIp } from "../lib/self-ip";
  import { handOver, listen as listenSelfIp, returnUrl, runUrl, selfIpInHash, SHORTCUT_NAME, withoutSelfIp } from "../lib/shortcut-ip";
  import { formatHostPort, parseHostPort } from "../lib/host-port";
  import { parseRelayLink } from "../lib/relay-rtc";
  import { t, type I18nKey } from "../lib/i18n";
  import {
    base64ToBytes,
    MDNS_IPV4,
    MDNS_IPV6,
    MDNS_PORT,
    RELAY_DEVICE_PORT,
    RELAY_PAGE_PORT,
    socatCommand,
    toHex,
  } from "../lib/manual-relay";
  import { PipBoard } from "../lib/pip";
  import { SITE_URL } from "../lib/site";
  import { app } from "../state/app-state.svelte";
  import { pairingStore } from "../state/pairing.svelte";
  import { routeFor } from "../worker/tailnet-peers";
  import { addPairedDevice, connectionReady, nodeLabel } from "./actions";
  import HostPicker from "./HostPicker.svelte";
  import QrScanner from "./QrScanner.svelte";

  let { onPaired }: { onPaired?: () => void } = $props();

  const HOST_NAME = "Sideinstall Web";

  type Method = "relay" | "manual" | "direct";
  type HelperOs = "windows" | "unix" | "swift";
  type Stage = "idle" | "connecting" | "advertising" | "device" | "code" | "paired" | "failed";

  // Only non-secret fields are remembered; the link (it has the relay's
  // ICE password) stays in this tab.
  interface Saved {
    method?: Method;
    os?: HelperOs;
    deviceHost?: string;
    relayHost?: string;
    relayPort?: string;
    announceHost?: string;
  }
  const saved = JSON.parse(localStorage.getItem("siw.pair") ?? "{}") as Saved;
  const LINK_KEY = "siw.pair.link";

  // Opened from a pairing relay's QR code by the Camera app: the link is the page's own address.
  const openedFromLink = parseRelayLink(location.hash) ? location.href : null;
  if (openedFromLink) {
    sessionStorage.setItem(LINK_KEY, openedFromLink);
    // Not again on reload: from then on the field keeps what's in it.
    history.replaceState(null, "", "#/devices?add");
  }

  // Opened by the shortcut with this iPhone's IP: hand it to the tab that asked.
  const handedIp = selfIpInHash(location.hash);
  if (handedIp) history.replaceState(null, "", withoutSelfIp(location.hash));

  const guessOs: HelperOs = /Windows/.test(navigator.userAgent) ? "windows" : "unix";
  // "helper": the retired pairing helper's place.
  const savedMethod = (saved.method as string) === "helper" ? "relay" : saved.method;
  let method = $state<Method>(openedFromLink ? "relay" : (savedMethod ?? "relay"));
  let os = $state<HelperOs>(saved.os ?? guessOs);
  let linkText = $state(sessionStorage.getItem(LINK_KEY) ?? "");
  let scanning = $state(false);
  let relayHost = $state(saved.relayHost ?? "");
  let relayPort = $state(saved.relayPort ?? String(RELAY_PAGE_PORT));
  let announceHost = $state(saved.announceHost ?? "");
  let packetFormat = $state<"hex" | "base64">("hex");
  /** The address to keep for the device after pairing (e.g. its tailnet 100.x); empty = the Wi-Fi IP seen while pairing. */
  let deviceHost = $state(saved.deviceHost ?? "");

  /** How the page reaches the relay, for the status line ("Tailscale exit node iphone171"). */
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
  let copied = $state<string | null>(null);
  let video = $state<HTMLVideoElement>();
  let startButton = $state<HTMLButtonElement>();
  let board: PipBoard | undefined;

  // The pairing relay's installer and Swift version are on this site
  // (scripts/publish-site.sh); binaries are WISPProxy's release assets.
  const SITE = SITE_URL.replace(/\/$/, "");
  const unixCommand = `curl -fsSL ${SITE}/relay.sh | sh`;
  const WINDOWS_RELAY = "https://github.com/sideinstall/WISPProxy/releases/latest/download/wispproxy-lite-windows-x86_64.exe";

  /** The pairing relay's link (its QR code), parsed. */
  const relayLink = $derived(parseRelayLink(linkText));
  const relay = $derived(parseHostPort(relayHost, Number(relayPort) || RELAY_PAGE_PORT));
  const relayPortOk = $derived(/^\d{1,5}$/.test(relayPort.trim()) && Number(relayPort) >= 1 && Number(relayPort) <= 65535);
  /** Where the iPhone connects in Manual Relay: the relay's LAN address. */
  const announceAddress = $derived(parseHostPort(announceHost.trim() || relayHost, RELAY_DEVICE_PORT)?.host ?? null);
  /** The Wisp relay can listen and send UDP (WISPProxy's socket extension): Direct goes through it. */
  let relaySockets = $state(false);
  $effect(() => {
    const mode = app.state?.connection.mode;
    if (method !== "direct" || (mode !== "wisp" && mode !== "dev") || !connectionReady()) {
      relaySockets = false;
      return;
    }
    // Asked again every few seconds until it can: the Worker may not have
    // the connection settings yet, or the relay may start later.
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const ask = () =>
      void engine
        .call("relayCaps", {})
        .catch(() => ({ sockets: false }))
        .then((c) => {
          if (!live) return;
          relaySockets = c.sockets;
          if (!c.sockets) timer = setTimeout(ask, 3000);
        });
    ask();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });
  /** Through a Wisp relay, the listener sees which IP the iPhone connected from. */
  const seesDeviceIp = $derived(method === "relay" || (method === "direct" && relaySockets));
  const directReady = $derived(
    connectionReady() && (app.state?.connection.mode === "tailscale" || relaySockets),
  );
  const running = $derived(stage !== "idle" && stage !== "paired" && stage !== "failed");

  // ---------------------------------------------------------------- announce mode

  type SelfIpFrom = "camera" | "shortcut" | "typed";
  /** This iPhone's Wi-Fi IPv4 as the user gave it or the page found it (not one guessed from the relay). */
  let selfIp = $state(handedIp ?? "");
  let selfIpFrom = $state<SelfIpFrom | null>(handedIp ? "shortcut" : null);
  let selfIpBusy = $state(false);
  let selfIpNote = $state<string | null>(null);
  let handedBack = $state(false);
  /** What the relay says about this connection; null until asked. */
  let endpoints = $state<Endpoints | null>(null);
  // Asked for this iPhone's address (the shortcut came back): that was for Direct.
  let announceMode = $state<AnnounceMode>(handedIp ? "unicast" : "broadcast");
  /** The user picked a mode: the guess no longer changes it, until the relay changes. */
  let modeTouched = $state(!!handedIp);

  /** The user went for this iPhone's address (camera, shortcut): they mean Direct. */
  function chooseUnicast() {
    if (guess.unicast === "off") return;
    announceMode = "unicast";
    modeTouched = true;
  }

  const selfIpValid = $derived(isIpv4(selfIp.trim()) ? selfIp.trim() : null);
  const tailscaleDirect = $derived(method === "direct" && app.state?.connection.mode === "tailscale");
  const guess = $derived(
    guessAnnounce({ method, tailscale: tailscaleDirect, endpoints, selfIp: selfIpValid, manualHost: announceAddress }),
  );
  /** Where Direct sends: the guess, which prefers the page's own address. */
  const unicastTarget = $derived(guess.target);

  // A new relay (or way to pair): ask again and guess again.
  let firstRelay = true;
  $effect(() => {
    void method;
    void relayLink;
    untrack(() => {
      endpoints = null;
      // Not on the first run: a mode the shortcut chose stays.
      if (!firstRelay) modeTouched = false;
      firstRelay = false;
    });
  });
  $effect(() => {
    const preferred = guess.preferred;
    if (!untrack(() => modeTouched)) announceMode = preferred;
  });
  $effect(() => {
    if (guess.unicast === "off" && announceMode === "unicast") announceMode = "broadcast";
  });

  // Direct through the page's Wisp relay: once it is up (it can listen), ask it.
  $effect(() => {
    if (method !== "direct" || !relaySockets) return;
    let live = true;
    void engine
      .call("relayEndpoints", {})
      .then((e) => live && (endpoints = e))
      .catch(() => live && (endpoints = { relay: true, relayIp: null, peerIp: null, relayPrefix: null }));
    return () => {
      live = false;
    };
  });
  // Another Relay: ask the relay at the link (a short connection of its own).
  $effect(() => {
    const link = relayLink ? linkText.trim() : "";
    if (method !== "relay" || !link) return;
    let live = true;
    const timer = setTimeout(() => {
      void engine
        .call("relayEndpoints", { link })
        .then((e) => live && (endpoints = e))
        .catch(() => live && (endpoints = { relay: true, relayIp: null, peerIp: null, relayPrefix: null }));
    }, 400);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });

  // The shortcut hands the IP back to this tab, or this tab hands it on.
  $effect(() =>
    listenSelfIp((ip) => {
      selfIp = ip;
      selfIpFrom = "shortcut";
      selfIpNote = t("pair.selfIp.gotShortcut");
      chooseUnicast();
    }),
  );
  if (handedIp) void handOver(handedIp).then((taken) => (handedBack = taken));

  async function selfIpFromCamera(askCamera: boolean) {
    selfIpBusy = true;
    if (askCamera) selfIpNote = null;
    try {
      const r = await readSelfIp(askCamera);
      if (r.ip) {
        selfIp = r.ip;
        selfIpFrom = "camera";
        selfIpNote = t("pair.selfIp.gotCamera");
        if (askCamera) chooseUnicast();
      } else if (askCamera) {
        selfIpNote = t(r.masked ? "pair.selfIp.masked" : "pair.selfIp.none");
      }
    } catch (e) {
      if (askCamera) selfIpNote = t("pair.selfIp.refused", { message: e instanceof Error ? e.message : String(e) });
    } finally {
      selfIpBusy = false;
    }
  }

  const shortcutHref = runUrl(returnUrl(location));

  const situationText = $derived.by(() => {
    const ip = endpoints?.relayIp ?? "?";
    switch (guess.situation) {
      case "pending":
        // Only while there is a relay to ask.
        return (method === "relay" && relayLink) || (method === "direct" && relaySockets) ? t("pair.situation.pending") : "";
      case "same_device":
        return t("pair.situation.same_device", { ip });
      case "lan_relay":
        return t("pair.situation.lan_relay", { relay: ip, peer: endpoints?.peerIp ?? "?" });
      default:
        return t(`pair.situation.${guess.situation}` as I18nKey);
    }
  });

  const announceReady = $derived(announceMode === "broadcast" || !!unicastTarget);
  const canStart = $derived.by(() => {
    if (running || !announceReady) return false;
    if (method === "relay") return !!relayLink;
    if (method === "manual") return !!prepared && !!relay && relayPortOk && connectionReady();
    return directReady;
  });

  $effect(() => {
    const keep: Saved = { method, os, deviceHost, relayHost, relayPort, announceHost };
    localStorage.setItem("siw.pair", JSON.stringify(keep));
  });
  $effect(() => {
    if (linkText.trim()) sessionStorage.setItem(LINK_KEY, linkText.trim());
    else sessionStorage.removeItem(LINK_KEY);
  });

  // ---------------------------------------------------------------- Swift

  let swiftSource = $state<string | null>(null);
  let swiftFailed = $state(false);
  $effect(() => {
    if (method !== "relay" || os !== "swift" || swiftSource !== null) return;
    untrack(() => {
      swiftFailed = false;
      fetch(`${SITE}/wisp-relay.swift`)
        .then((r) => (r.ok ? r.text() : Promise.reject(new Error(String(r.status)))))
        .then((text) => (swiftSource = text))
        .catch(() => (swiftFailed = true));
    });
  });

  // ---------------------------------------------------------------- Manual Relay

  /** The identity and announcement for Manual Relay, made for `announceAddress`. */
  let prepared = $state<PreparedPairing | null>(null);
  let preparedFor = $state("");
  let prepareError = $state<string | null>(null);
  $effect(() => {
    const address = announceAddress;
    if (method !== "manual" || !address) return;
    if (untrack(() => preparedFor === address && prepared)) return;
    void makeIdentity(address);
  });

  async function makeIdentity(address: string) {
    prepareError = null;
    try {
      prepared = await engine.call("pairPrepare", { hostName: HOST_NAME, address, devicePort: RELAY_DEVICE_PORT });
      preparedFor = address;
    } catch (e) {
      prepared = null;
      prepareError = e instanceof Error ? e.message : String(e);
    }
  }

  const packetText = $derived.by(() => {
    if (!prepared) return "";
    return packetFormat === "hex" ? toHex(base64ToBytes(prepared.announce)) : prepared.announce;
  });
  const goodbyeText = $derived.by(() => {
    if (!prepared) return "";
    return packetFormat === "hex" ? toHex(base64ToBytes(prepared.goodbye)) : prepared.goodbye;
  });
  const socatLine = $derived(
    socatCommand(relayPortOk ? Number(relayPort) : RELAY_PAGE_PORT, RELAY_DEVICE_PORT, !!relay?.host.includes(":"), !!announceAddress?.includes(":")),
  );
  const mdnsGroup = $derived(announceAddress?.includes(":") ? `[${MDNS_IPV6}]:${MDNS_PORT}` : `${MDNS_IPV4}:${MDNS_PORT}`);
  const packetHint = $derived(
    announceMode === "unicast"
      ? t("pair.manual.packetHintUnicast", { target: `${unicastTarget ?? "?"}:${MDNS_PORT}` })
      : t("pair.manual.packetHint", { group: mdnsGroup }),
  );

  // ---------------------------------------------------------------- QR code

  function onScanned(text: string) {
    scanning = false;
    linkText = text;
    // The scan used the camera, so Safari now shows real addresses: read this iPhone's.
    if (!selfIpValid) void selfIpFromCamera(false);
    // Starting needs a tap of its own (the PiP window opens only during one).
    queueMicrotask(() => startButton?.scrollIntoView({ block: "center", behavior: "smooth" }));
  }

  // ---------------------------------------------------------------- pairing

  // A ticking clock while connecting, so a slow dial doesn't look like nothing.
  $effect(() => {
    if (!running) return;
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });
  const elapsed = $derived(running ? Math.max(0, Math.round((now - startedAt) / 1000)) : 0);

  /** What the page connects to, for the status line and the PiP window. */
  function targetLabel(): string {
    if (method === "manual") return relay ? formatHostPort(relay, -1) : relayHost.trim();
    if (method === "direct") return relaySockets ? t("pair.direct.relayLabel") : t("pair.direct.label");
    return relayLink ? formatHostPort(relayLink.candidates[0], -1) : linkText.trim();
  }

  async function describeRoute(): Promise<string> {
    if (method === "relay") return t("pair.route.webrtc");
    if (method === "direct") return relaySockets ? t("pair.route.relayLan") : t("pair.route.direct");
    const host = relay?.host;
    const mode = app.state?.connection.mode;
    if (mode === "tailscale") {
      // A subnet router is what reaches a LAN address; an exit node only
      // carries internet traffic and usually doesn't reach its own LAN.
      const st = await engine.call("tailscaleStatus", {}).catch(() => null);
      const subnet = host ? routeFor(host, st?.subnetRoutes ?? []) : null;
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
        if (stage === "device" || stage === "code") return;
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
    board?.show({ title: t("pip.connecting"), big: targetLabel(), small: t("pip.connectingSmall") });
    void describeRoute().then((r) => {
      route = r;
      if (stage === "connecting") board?.show({ title: t("pip.connecting"), big: targetLabel(), small: r });
    });
    void run();
  }

  async function pairOnce(): Promise<PairResult> {
    const announce = { mode: announceMode, target: announceMode === "unicast" ? (unicastTarget ?? undefined) : undefined };
    if (method === "direct") return engine.call("pairDirect", { hostName: HOST_NAME, announce });
    if (method === "manual") return engine.call("pairRaw", { identity: prepared!.identity, host: relay!.host, port: relay!.port });
    return engine.call("pairViaRelay", { link: linkText.trim(), hostName: HOST_NAME, announce });
  }

  async function run() {
    try {
      const r = await pairOnce();
      result = r;
      stage = "paired";
      const bytes = Uint8Array.from(atob(r.pairingFile), (c) => c.charCodeAt(0));
      pairingStore.current = { bytes, fileName: fileNameFor(r), deviceIp: r.deviceIp, deviceName: r.device.name, bridgeUrl: "" };
      await addPairedDevice(r, deviceHost.trim());
      // A Manual Relay identity is used up: the next pairing gets a new one.
      if (method === "manual") prepared = null;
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
      "refused", "blocked", "timeout", "unreachable", "connection_lost",
      "wrong_code", "rejected", "not_ip", "unsupported", "mdns_failed", "bad_identity", "no_target", "no_relay_ip",
    ];
    if (err.code === "rtc_failed") return t("pair.err.rtc_failed", { message: err.message });
    if (err.code && known.includes(err.code)) return t(`pair.err.${err.code}` as I18nKey, { message: err.message });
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

  async function copy(text: string, key: string, ev: Event) {
    // The clipboard API needs a secure context; the dev site on a LAN
    // address isn't one, so fall back to selecting the text.
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const field = (ev.currentTarget as HTMLElement).closest(".copyable")?.querySelector("input, textarea") as
        | HTMLInputElement
        | HTMLTextAreaElement
        | null;
      field?.select();
      document.execCommand("copy");
    }
    copied = key;
    setTimeout(() => (copied = copied === key ? null : copied), 2000);
  }

  const stageText = $derived.by(() => {
    switch (stage) {
      case "connecting":
        return t("pair.stage.connecting", { target: targetLabel(), route: route || "…", s: elapsed });
      case "advertising":
        return t(method === "manual" ? "pair.stage.relayWaiting" : "pair.stage.advertising", { name: HOST_NAME });
      case "device":
        return deviceIp ? t("pair.stage.device", { ip: deviceIp }) : t("pair.stage.deviceNoIp");
      case "code":
        return t("pair.stage.code");
      default:
        return "";
    }
  });
</script>

<div class="pair">
  <section class="card step">
    <h2>{t("pair.how")}</h2>
    <fieldset class="segmented">
      <legend class="visually-hidden">{t("pair.how")}</legend>
      {#each [["relay", "pair.method.relay"], ["manual", "pair.method.manual"], ["direct", "pair.method.direct"]] as [value, key] (value)}
        <label>
          <input type="radio" name="pair-method" {value} bind:group={method} disabled={running} />
          <span>{t(key as I18nKey)}</span>
        </label>
      {/each}
    </fieldset>

    {#if method === "relay"}
      <p class="muted">{t("pair.relay.intro")}</p>
      <fieldset class="segmented">
        <legend class="visually-hidden">{t("pair.helper.os")}</legend>
        {#each [["windows", "Windows"], ["unix", "Linux / macOS"], ["swift", "iPad"]] as [value, label] (value)}
          <label>
            <input type="radio" name="helper-os" {value} bind:group={os} />
            <span>{label}</span>
          </label>
        {/each}
      </fieldset>

      {#if os === "windows"}
        <div class="actions">
          <a class="button" href={WINDOWS_RELAY}>{t("pair.helper.download")}</a>
        </div>
        <small class="muted">{t("pair.windowsHint")}</small>
      {:else if os === "unix"}
        <div class="copyable row">
          <input class="mono" type="text" readonly value={unixCommand} aria-label={t("pair.helper.unix")} />
          <button class="button secondary small" type="button" onclick={(e) => copy(unixCommand, "unix", e)}>
            {copied === "unix" ? t("pair.copied") : t("pair.copy")}
          </button>
        </div>
        <small class="muted">{t("pair.step1Hint")}</small>
      {:else}
        <p class="muted">{t("pair.swift.intro")}</p>
        <div class="copyable">
          <textarea class="mono code-box" readonly aria-label="wisp-relay.swift" value={swiftSource ?? (swiftFailed ? "" : t("pair.swift.loading"))}></textarea>
          <div class="actions">
            <button class="button secondary small" type="button" disabled={!swiftSource} onclick={(e) => copy(swiftSource ?? "", "swift", e)}>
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

      <label>
        <span>{t("pair.link.label")}</span>
        <div class="row">
          <input
            type="text"
            class="mono"
            bind:value={linkText}
            placeholder="https://…/#/devices?pair&relay=…&rtc=…"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            disabled={running}
          />
          <button class="button secondary small icon" type="button" disabled={running} onclick={() => (scanning = true)} aria-label={t("pair.link.scan")} title={t("pair.link.scan")}>
            <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M20 16v2a2 2 0 0 1-2 2h-2M8 20H6a2 2 0 0 1-2-2v-2" />
              <rect x="8" y="8" width="8" height="8" rx="1" />
            </svg>
          </button>
        </div>
        <small class="muted">{t("pair.link.hint")}</small>
      </label>
      {#if linkText.trim() && !relayLink}
        <p class="warn">{t("pair.link.bad")}</p>
      {:else if relayLink}
        <p class="ok small">{t("pair.link.rtc", { hosts: relayLink.candidates.map((c) => formatHostPort(c, -1)).join(" · ") })}</p>
        {#if !relayLink.pairing}<p class="muted small">{t("pair.link.fullRelay")}</p>{/if}
      {/if}
    {:else if method === "manual"}
      <p class="muted">{t("pair.manual.intro")}</p>
      <div class="grid2">
        <label>
          <span>{t("pair.manual.host")}</span>
          <input type="text" bind:value={relayHost} placeholder="192.168.1.23" autocomplete="off" spellcheck="false" disabled={running} />
        </label>
        <label>
          <span>{t("pair.manual.port")}</span>
          <input type="text" inputmode="numeric" bind:value={relayPort} placeholder={String(RELAY_PAGE_PORT)} disabled={running} />
        </label>
      </div>
      <details>
        <summary>{t("pair.manual.announceTitle")}</summary>
        <label>
          <span>{t("pair.manual.announceHost")}</span>
          <input type="text" bind:value={announceHost} placeholder={relayHost || "192.168.1.23"} autocomplete="off" spellcheck="false" disabled={running} />
          <small class="muted">{t("pair.manual.announceHint")}</small>
        </label>
      </details>
      {#if relayHost.trim() && !relay}<p class="warn">{t("pair.err.not_ip")}</p>{/if}
      {#if prepareError}<p class="bad">{prepareError}</p>{/if}

      {#if prepared && announceAddress}
        <h3>{t("pair.manual.packetTitle")}</h3>
        <p class="muted small">{packetHint}</p>
        <fieldset class="segmented narrow">
          <legend class="visually-hidden">{t("pair.manual.format")}</legend>
          <label><input type="radio" name="packet-format" value="hex" bind:group={packetFormat} /><span>Hex</span></label>
          <label><input type="radio" name="packet-format" value="base64" bind:group={packetFormat} /><span>Base64</span></label>
        </fieldset>
        <div class="copyable">
          <textarea class="mono code-box short" readonly value={packetText} aria-label={t("pair.manual.packetTitle")}></textarea>
          <div class="actions">
            <button class="button secondary small" type="button" onclick={(e) => copy(packetText, "packet", e)}>
              {copied === "packet" ? t("pair.copied") : t("pair.copy")}
            </button>
            <button class="button secondary small" type="button" disabled={running} onclick={() => announceAddress && makeIdentity(announceAddress)}>
              {t("pair.manual.renew")}
            </button>
          </div>
        </div>
        <details>
          <summary>{t("pair.manual.goodbyeTitle")}</summary>
          <div class="copyable">
            <textarea class="mono code-box short" readonly value={goodbyeText} aria-label={t("pair.manual.goodbyeTitle")}></textarea>
            <button class="button secondary small" type="button" onclick={(e) => copy(goodbyeText, "goodbye", e)}>
              {copied === "goodbye" ? t("pair.copied") : t("pair.copy")}
            </button>
          </div>
        </details>

        <h3>{t("pair.manual.socatTitle")}</h3>
        <div class="copyable row">
          <input class="mono" type="text" readonly value={socatLine} aria-label={t("pair.manual.socatTitle")} />
          <button class="button secondary small" type="button" onclick={(e) => copy(socatLine, "socat", e)}>
            {copied === "socat" ? t("pair.copied") : t("pair.copy")}
          </button>
        </div>
        <small class="muted">{t("pair.manual.socatHint", { page: relayPortOk ? relayPort : RELAY_PAGE_PORT, device: RELAY_DEVICE_PORT })}</small>
      {/if}
      <p class="muted small">{t("pair.manual.yourJob")}</p>
      {#if !connectionReady()}<p class="warn">{t("pair.needConnection")}</p>{/if}
    {:else}
      {#if relaySockets}
        <p class="muted">{t("pair.direct.relayReady")}</p>
      {:else}
        <p class="muted">{t("pair.direct.intro")}</p>
        <ul class="muted small options">
          <li>{t("pair.direct.wisp")}</li>
          <li>{t("pair.direct.tailscale")}</li>
          <li>{t("pair.direct.vpn")}</li>
        </ul>
      {/if}
      {#if !directReady}<p class="warn">{t("pair.direct.notReady")}</p>{/if}
    {/if}

    <h3>{t("pair.announce.title")}</h3>
    {#if handedBack}<p class="ok small">{t("pair.shortcut.handed")}</p>{/if}
    <fieldset class="segmented">
      <legend class="visually-hidden">{t("pair.announce.title")}</legend>
      {#each [["broadcast", "pair.announce.broadcast"], ["unicast", "pair.announce.unicast"]] as [value, key] (value)}
        <label>
          <input
            type="radio"
            name="announce-mode"
            {value}
            bind:group={announceMode}
            onchange={() => (modeTouched = true)}
            disabled={running || (value === "unicast" && guess.unicast === "off")}
          />
          <span>{t(key as I18nKey)}</span>
        </label>
      {/each}
    </fieldset>
    {#if situationText}<p class="muted small">{situationText}</p>{/if}
    {#if announceMode === "broadcast"}
      <small class="muted">{t("pair.announce.broadcastHint")}</small>
      {#if guess.broadcast === "warn"}<p class="warn small">{t("pair.announce.broadcastWarn")}</p>{/if}
      {#if guess.unicast === "off"}<p class="muted small">{t("pair.announce.unicastOff")}</p>{/if}
    {:else}
      <small class="muted">{t("pair.announce.unicastHint")}</small>
      <label>
        <span>{t("pair.selfIp.label")}</span>
        <div class="row row3">
          <input
            type="text"
            class="mono"
            inputmode="decimal"
            bind:value={selfIp}
            oninput={() => ((selfIpFrom = "typed"), (selfIpNote = null))}
            placeholder={guess.targetFrom === "relay" && guess.target ? guess.target : "192.168.1.23"}
            autocomplete="off"
            spellcheck="false"
            disabled={running}
          />
          <button
            class="button secondary small icon"
            type="button"
            disabled={running || selfIpBusy}
            onclick={() => selfIpFromCamera(true)}
            aria-label={t("pair.selfIp.camera")}
            title={t("pair.selfIp.camera")}
          >
            <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M4 8a2 2 0 0 1 2-2h2l1.5-2h5L16 6h2a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z" />
              <circle cx="12" cy="12.5" r="3.5" />
            </svg>
          </button>
          <a
            class="button secondary small icon"
            href={shortcutHref}
            aria-label={t("pair.selfIp.shortcut")}
            title={t("pair.selfIp.shortcut")}
          >
            <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <rect x="4" y="4" width="16" height="16" rx="4" />
              <path d="M9 15l6-6M10 9h5v5" />
            </svg>
          </a>
        </div>
        {#if !selfIpValid && guess.targetFrom === "relay" && guess.target}
          <small class="muted">{t("pair.selfIp.fromRelay", { ip: guess.target })}</small>
        {/if}
        <small class="muted">{selfIpBusy ? t("pair.selfIp.reading") : (selfIpNote ?? t("pair.selfIp.hint"))}</small>
      </label>
      {#if selfIp.trim() && !selfIpValid}<p class="warn small">{t("pair.err.not_ip")}</p>{/if}
      {#if guess.mismatch}
        <p class="warn small">{t("pair.selfIp.mismatch", { seen: endpoints?.peerIp ?? endpoints?.relayIp ?? "?", self: selfIpValid ?? "?" })}</p>
      {/if}
      {#if guess.unicast === "needs_ip" && !selfIpValid}<p class="warn small">{t("pair.err.no_target")}</p>{/if}
      <details>
        <summary>{t("pair.shortcut.howTitle")}</summary>
        <p class="muted small">{t("pair.shortcut.how", { name: SHORTCUT_NAME })}</p>
      </details>
    {/if}
  </section>

  <section class="card step">
    <h2>{t("pair.startTitle")}</h2>
    <HostPicker
      value={deviceHost}
      device={{ name: "", model: "" }}
      label={t("pair.deviceHost")}
      hint={seesDeviceIp ? t("pair.deviceHostHint") : t("pair.deviceHostHintNoIp")}
      placeholder={seesDeviceIp ? t("pair.deviceHostPlaceholder") : t("pair.deviceHostPlaceholderNoIp")}
      disabled={running}
      onchange={(h) => (deviceHost = h)}
    />
    <p class="muted">{t("pair.step3Hint")}</p>
    <p class="muted">{t("pair.devMode")}</p>
    <div class="actions">
      <button class="button" type="button" bind:this={startButton} disabled={!canStart} onclick={start}>
        {stage === "failed" ? t("pair.retry") : t("pair.start")}
      </button>
    </div>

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
      {#if failedWhile === "connecting" && method === "relay"}
        <p class="muted">{t("pair.hint.direct")}</p>
      {:else if method === "manual" && (failedWhile === "connecting" || failedWhile === "advertising")}
        <p class="muted">{t("pair.hint.manual")}</p>
      {/if}
    {/if}
  </section>

  {#if result}
    <section class="card step" aria-live="polite">
      <h2 class="ok">{t("pair.result", { name: result.device.name, model: result.device.model })}</h2>
      {#if result.deviceIp}<p class="muted">{t("pair.resultIp", { ip: result.deviceIp })}</p>{/if}
      {#if deviceHost.trim() && deviceHost.trim() !== result.deviceIp}
        <p class="muted">{t("pair.resultHost", { host: deviceHost.trim() })}</p>
      {:else if !result.deviceIp}
        <p class="warn">{t("pair.resultNoHost")}</p>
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

{#if scanning}
  <QrScanner
    title={t("pair.link.scanTitle")}
    accept={(text) => parseRelayLink(text) !== null}
    onResult={onScanned}
    onClose={() => (scanning = false)}
  />
{/if}

<style>
  .pair {
    display: grid;
    gap: 16px;
    max-width: var(--content-max);
  }

  .step {
    display: grid;
    gap: 12px;
  }

  h2 {
    margin: 0;
    font-size: 1.05rem;
  }

  h3 {
    margin: 4px 0 0;
    font-size: 0.95rem;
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

  .segmented label > span {
    font-weight: inherit;
  }

  .segmented.narrow {
    max-width: 240px;
  }

  input[type="text"],
  textarea {
    width: 100%;
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
  }

  .code-box {
    min-height: 220px;
    padding: 10px 12px;
    resize: vertical;
    white-space: pre;
    overflow: auto;
  }

  .code-box.short {
    min-height: 96px;
    white-space: pre-wrap;
    word-break: break-all;
  }

  .copyable {
    display: grid;
    gap: 8px;
  }

  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 8px;
    align-items: center;
  }

  .row3 {
    grid-template-columns: minmax(0, 1fr) auto auto;
  }

  .grid2 {
    display: grid;
    grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
    gap: 8px;
  }

  .icon {
    padding: 0 12px;
  }

  details {
    display: grid;
    gap: 8px;
  }

  summary {
    cursor: pointer;
    color: var(--accent);
  }

  .options {
    margin: 0;
    padding-left: 20px;
    display: grid;
    gap: 4px;
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.85rem;
  }

  small,
  .small {
    font-size: 0.85rem;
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
