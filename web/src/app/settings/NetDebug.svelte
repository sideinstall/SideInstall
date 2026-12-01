<script lang="ts">
  // Settings › Network debug: curl, ping, a path view and netcat, all over
  // the page's own connection (tailscale-web, or the Wisp relay), so it shows
  // what the page itself can reach.
  import { onDestroy } from "svelte";
  import { engine, errorText } from "../../engine-client";
  import type { NetEvent, ProbeResult, TailscalePingResult, TailscaleStatus } from "../../engine-client/protocol";
  import { t, type I18nKey } from "../../lib/i18n";
  import { encodeMessage, isIpLiteral, parseHeaderLines, parseTarget, showBytes, type LineEnding } from "../../lib/netdebug";
  import { app } from "../../state/app-state.svelte";
  import { routeFor } from "../../worker/tailnet-peers";
  import { nodeLabel } from "../actions";

  type Tool = "curl" | "ping" | "path" | "nc";
  const tools: Tool[] = ["curl", "ping", "path", "nc"];
  let tool = $state<Tool>("curl");
  const mode = $derived(app.state?.connection.mode ?? "dev");
  const tailnet = $derived(mode === "tailscale");
  let seq = 0;
  const sessionId = (kind: string) => `${kind}-${++seq}-${Date.now()}`;

  // ------------------------------------------------------------ curl

  const METHODS = ["GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS"];
  let method = $state("GET");
  let url = $state("https://gsa.apple.com/");
  let headersText = $state("");
  let bodyText = $state("");
  let curlOut = $state("");
  let curlBusy = $state(false);
  const sendsBody = $derived(method === "POST" || method === "PUT");

  async function runCurl() {
    curlBusy = true;
    curlOut = "";
    const session = sessionId("curl");
    const off = engine.onNet((e) => {
      if (e.session === session && e.kind === "trace") curlOut += `${e.line}\n`;
    });
    try {
      const headers = parseHeaderLines(headersText);
      const body = sendsBody ? new TextEncoder().encode(bodyText) : new Uint8Array();
      const r = await engine.call("httpDebug", { session, method, url: url.trim(), headers, body });
      if (r.bytes) curlOut += `\n${r.text}${r.text.endsWith("\n") ? "" : "\n"}`;
    } catch (e) {
      curlOut += `\n${t("net.failed")}: ${errorText(e)}\n`;
    } finally {
      off();
      curlBusy = false;
    }
  }

  // ------------------------------------------------------------ ping

  let pingTarget = $state("");
  let pingKind = $state<"tcp" | "icmp" | "tailscale">("tcp");
  let pingCount = $state(4);
  let pingOut = $state("");
  let pinging = $state(false);
  let stopPing = false;
  $effect(() => {
    if (!tailnet && pingKind !== "tcp") pingKind = "tcp";
  });

  /** An IP for ICMP and traceroute: the literal, or a tailnet machine name looked up in the peer list. */
  async function resolveIp(host: string): Promise<string | null> {
    if (isIpLiteral(host)) return host;
    const st = await engine.call("tailscaleStatus", {}).catch(() => null);
    const name = host.toLowerCase();
    return st?.peers.find((p) => p.name.toLowerCase() === name)?.ip ?? null;
  }

  function describePing(r: TailscalePingResult, target: string): string {
    if (!r.alive) return t("net.ping.noReply", { target, err: r.err || "?" });
    const via = r.endpoint ? t("net.ping.direct", { endpoint: r.endpoint }) : t("net.ping.derp", { region: r.derpRegionCode || "?" });
    return t("net.ping.reply", { node: r.nodeName || target, ip: r.nodeIP, ms: r.rttMs.toFixed(1), via });
  }

  async function runPing() {
    const target = parseTarget(pingTarget);
    if (!target || (pingKind === "tcp" && !target.port)) {
      pingOut = `${t(pingKind === "tcp" ? "net.ping.needPort" : "net.badTarget")}\n`;
      return;
    }
    let icmpIp = "";
    if (pingKind === "icmp") {
      icmpIp = (await resolveIp(target.host)) ?? "";
      if (!icmpIp) {
        pingOut = `${t("net.ping.needIp")}\n`;
        return;
      }
    }
    pinging = true;
    stopPing = false;
    pingOut = "";
    const times: number[] = [];
    let sent = 0;
    for (let i = 0; i < pingCount && !stopPing; i++) {
      if (i) await new Promise((r) => setTimeout(r, 1000));
      sent++;
      try {
        if (pingKind === "tailscale") {
          const r = await engine.call("tailscalePing", { addr: target.host });
          if (r.alive) times.push(r.rttMs);
          pingOut += `${describePing(r, target.host)}\n`;
        } else if (pingKind === "icmp") {
          const r = await engine.call("icmpEcho", { host: icmpIp, ttl: 0, timeoutMs: 3000, seq: i + 1 });
          if (r.kind === "reply") times.push(r.rttMs);
          pingOut += `${r.kind === "reply" ? t("net.ping.icmpReply", { from: r.from, ms: r.rttMs.toFixed(1), seq: i + 1 }) : t("net.ping.icmpTimeout", { target: icmpIp, seq: i + 1 })}\n`;
        } else {
          const r = await engine.call("tcpPing", { host: target.host, port: target.port, timeoutMs: 5000 });
          times.push(r.ms);
          pingOut += `${t("net.ping.tcp", { target: `${target.host}:${target.port}`, ms: r.ms.toFixed(1) })}\n`;
        }
      } catch (e) {
        pingOut += `${t("net.ping.failed", { err: errorText(e) })}\n`;
      }
    }
    if (sent) {
      const stats = times.length
        ? t("net.ping.stats", {
            min: Math.min(...times).toFixed(1),
            avg: (times.reduce((a, b) => a + b, 0) / times.length).toFixed(1),
            max: Math.max(...times).toFixed(1),
          })
        : "";
      pingOut += `\n${t("net.ping.summary", { sent, ok: times.length })}${stats}\n`;
    }
    pinging = false;
  }

  // ------------------------------------------------------------ path

  let pathTarget = $state("");
  let pathOut = $state("");
  let tracing = $state(false);
  let stopTrace = false;
  const MAX_HOPS = 20;
  /** Consecutive silent hops after which the trace gives up. */
  const GIVE_UP = 4;

  function describeHop(ttl: number, r: ProbeResult): string {
    const n = String(ttl).padStart(2);
    if (r.kind === "timeout") return `${n}  *`;
    const tail =
      r.kind === "port_unreachable" || r.kind === "reply"
        ? t("net.path.reached")
        : r.kind === "unreachable" || r.kind === "error"
          ? t("net.path.unreachableHop", { type: r.icmpType, code: r.icmpCode })
          : "";
    return `${n}  ${r.from || "?"}  ${r.rttMs.toFixed(1)} ms${tail}`;
  }

  /** UDP traceroute through the tailnet: raise the hop limit until the destination answers. */
  async function traceroute(ip: string) {
    pathOut += `\n${t("net.path.traceTitle", { target: ip })}\n`;
    let silent = 0;
    for (let ttl = 1; ttl <= MAX_HOPS && !stopTrace; ttl++) {
      let r: ProbeResult;
      try {
        r = await engine.call("udpProbe", { host: ip, port: 33433 + ttl, ttl, timeoutMs: 3000 });
      } catch (e) {
        pathOut += `${t("net.failed")}: ${errorText(e)}\n`;
        return;
      }
      pathOut += `${describeHop(ttl, r)}\n`;
      if (r.kind === "port_unreachable" || r.kind === "reply" || r.kind === "unreachable") return;
      silent = r.kind === "timeout" ? silent + 1 : 0;
      if (silent >= GIVE_UP) {
        pathOut += `${t("net.path.giveUp", { n: GIVE_UP })}\n`;
        return;
      }
    }
  }

  async function hopTo(ip: string): Promise<string> {
    try {
      const r = await engine.call("tailscalePing", { addr: ip });
      if (!r.alive) return t("net.path.noReply", { err: r.err || "?" });
      return r.endpoint
        ? t("net.path.directHop", { endpoint: r.endpoint, ms: r.rttMs.toFixed(1) })
        : t("net.path.derpHop", { region: r.derpRegionCode || "?", ms: r.rttMs.toFixed(1) });
    } catch (e) {
      return errorText(e);
    }
  }

  async function runPath() {
    const target = parseTarget(pathTarget);
    if (!target) {
      pathOut = `${t("net.badTarget")}\n`;
      return;
    }
    tracing = true;
    stopTrace = false;
    const lines: string[] = [];
    const hop = (text: string) => {
      lines.push(`${lines.length + 1}  ${text}`);
      pathOut = `${t("net.path.note")}\n\n${lines.join("\n")}\n`;
    };
    pathOut = `${t("net.path.note")}\n`;
    try {
      if (!tailnet) {
        const relay = mode === "wisp" ? app.state?.connection.wispUrl : app.state?.connection.devUrl;
        hop(t("net.path.page"));
        hop(t("net.path.relay", { relay: relayHost(relay ?? "") }));
        hop(t("net.path.target", { target: target.host }));
      } else {
        const st: TailscaleStatus = await engine.call("tailscaleStatus", {});
        if (st.phase !== "running") {
          pathOut = `${t("tailnet.notConnected")}\n`;
          return;
        }
        hop(t("net.path.pageTailnet", { ip: st.ipv4 ?? "?" }));
        const name = target.host.toLowerCase();
        const peer = st.peers.find((p) => p.ip === target.host || p.name.toLowerCase() === name);
        const subnet = peer ? null : routeFor(target.host, st.subnetRoutes ?? []);
        const exit = st.exitNodes.find((n) => n.id === st.exitNodeId);
        if (peer) {
          hop(await hopTo(peer.ip));
          hop(t("net.path.peer", { name: peer.name, ip: peer.ip }));
        } else if (subnet) {
          const router = st.peers.find((p) => p.name === subnet.via);
          if (router) hop(await hopTo(router.ip));
          hop(t("net.path.subnetRouter", { name: subnet.via, ip: router?.ip ?? "?", prefix: subnet.prefix }));
          hop(t("net.path.lanTarget", { target: target.host }));
        } else if (exit) {
          hop(await hopTo(exit.tailscaleIP));
          hop(t("net.path.exitNode", { name: nodeLabel(exit), ip: exit.tailscaleIP }));
          hop(t(isPrivate(target.host) ? "net.path.exitLan" : "net.path.internet", { target: target.host }));
        } else {
          hop(t("net.path.noRoute", { target: target.host }));
        }
      }
      if (tailnet) {
        const ip = await resolveIp(target.host);
        if (ip) await traceroute(ip);
        else pathOut += `\n${t("net.path.traceNeedIp")}\n`;
      }
      if (target.port && !stopTrace) {
        try {
          const r = await engine.call("tcpPing", { host: target.host, port: target.port, timeoutMs: 8000 });
          pathOut += `\n${t("net.path.tcpOk", { target: `${target.host}:${target.port}`, ms: r.ms.toFixed(1) })}\n`;
        } catch (e) {
          pathOut += `\n${t("net.path.tcpFailed", { target: `${target.host}:${target.port}`, err: errorText(e) })}\n`;
        }
      }
    } catch (e) {
      pathOut += `\n${t("net.failed")}: ${errorText(e)}\n`;
    } finally {
      tracing = false;
    }
  }

  function relayHost(u: string): string {
    try {
      return new URL(u).host;
    } catch {
      return u || "?";
    }
  }

  function isPrivate(ip: string): boolean {
    return /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|169\.254\.)/.test(ip);
  }

  // ------------------------------------------------------------ netcat

  let ncProto = $state<"tcp" | "udp">("tcp");
  let ncDir = $state<"connect" | "listen">("connect");
  let ncTarget = $state("");
  let ncSession = $state<string | null>(null);
  let ncConns = $state<number[]>([]);
  let ncConn = $state<number | null>(null);
  let ncLog = $state<{ at: string; dir: "in" | "out" | "info"; conn?: number; text: string }[]>([]);
  let ncMessage = $state("");
  let ncMode = $state<"text" | "hex">("text");
  let ncEnding = $state<LineEnding>("\n");
  let ncBusy = $state(false);
  $effect(() => {
    if (!tailnet && (ncDir === "listen" || ncProto === "udp")) {
      ncDir = "connect";
      ncProto = "tcp";
    }
    if (ncProto === "udp" && ncDir === "listen") ncDir = "connect";
  });

  function log(dir: "in" | "out" | "info", text: string, conn?: number) {
    const at = new Date().toLocaleTimeString([], { hour12: false });
    // One line per message: a trailing newline would only add a blank line.
    ncLog = [...ncLog.slice(-499), { at, dir, conn, text: text.replace(/\n$/, "") }];
  }

  const offNet = engine.onNet((e: NetEvent) => {
    if (!ncSession || e.session !== ncSession) return;
    if (e.kind === "data" && e.data) log("in", showBytes(e.data), e.conn);
    else if (e.kind === "accepted" && e.conn !== undefined) {
      ncConns = [...ncConns, e.conn];
      ncConn = e.conn;
      log("info", t("net.nc.accepted", { conn: e.conn }), e.conn);
    } else if (e.kind === "closed" && e.conn !== undefined) {
      ncConns = ncConns.filter((c) => c !== e.conn);
      if (ncConn === e.conn) ncConn = ncConns.at(-1) ?? null;
      log("info", e.error ? t("net.nc.closedError", { conn: e.conn, err: e.error }) : t("net.nc.closed", { conn: e.conn }), e.conn);
      if (ncDir === "connect") ncSession = null;
    }
  });

  async function startNc() {
    ncBusy = true;
    ncLog = [];
    ncConns = [];
    ncConn = null;
    const session = sessionId("nc");
    try {
      if (ncDir === "connect") {
        const target = parseTarget(ncTarget);
        if (!target?.port) throw new Error(t("net.ping.needPort"));
        ncSession = session;
        const r = await engine.call("netConnect", { session, host: target.host, port: target.port, proto: ncProto });
        ncConns = [r.conn];
        ncConn = r.conn;
        const where = target.host.includes(":") ? `[${target.host}]:${target.port}` : `${target.host}:${target.port}`;
        log("info", t(ncProto === "udp" ? "net.nc.udpReady" : "net.nc.connected", { target: where, ms: r.ms.toFixed(1) }), r.conn);
      } else {
        const port = Number(ncTarget.trim() || "0");
        if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error(t("net.nc.badPort"));
        ncSession = session;
        const r = await engine.call("netListen", { session, port });
        log("info", t("net.nc.listening", { address: r.address }));
      }
    } catch (e) {
      ncSession = null;
      log("info", `${t("net.failed")}: ${errorText(e)}`);
    } finally {
      ncBusy = false;
    }
  }

  async function stopNc() {
    const session = ncSession;
    ncSession = null;
    ncConns = [];
    ncConn = null;
    if (session) await engine.call("netClose", { session }).catch(() => {});
    log("info", t("net.nc.stopped"));
  }

  async function sendNc() {
    if (!ncSession || ncConn === null) return;
    const data = encodeMessage(ncMessage, ncMode, ncEnding);
    if (!data) {
      log("info", t("net.nc.badHex"));
      return;
    }
    try {
      await engine.call("netSend", { session: ncSession, conn: ncConn, data });
      log("out", ncMode === "hex" ? ncMessage.trim() : showBytes(data), ncConn);
      ncMessage = "";
    } catch (e) {
      log("info", `${t("net.failed")}: ${errorText(e)}`);
    }
  }

  onDestroy(() => {
    offNet();
    stopPing = true;
    if (ncSession) void engine.call("netClose", { session: ncSession }).catch(() => {});
  });

  const ncText = $derived(
    ncLog.map((l) => `${l.at} ${l.dir === "in" ? "←" : l.dir === "out" ? "→" : "·"}${l.conn !== undefined && ncConns.length > 1 ? ` #${l.conn}` : ""} ${l.text}`).join("\n"),
  );
</script>

<section class="card net">
  <h2>{t("net.title")}</h2>
  <p class="muted">{t(tailnet ? "net.introTailscale" : "net.introRelay")}</p>

  <fieldset class="segmented">
    <legend class="visually-hidden">{t("net.title")}</legend>
    {#each tools as it (it)}
      <label>
        <input type="radio" name="net-tool" value={it} bind:group={tool} />
        <span>{t(`net.tool.${it}` as I18nKey)}</span>
      </label>
    {/each}
  </fieldset>

  {#if tool === "curl"}
    <div class="row">
      <select bind:value={method} aria-label={t("net.curl.method")}>
        {#each METHODS as m (m)}<option value={m}>{m}</option>{/each}
      </select>
      <input type="url" bind:value={url} placeholder="https://example.com/" autocapitalize="off" spellcheck="false" />
    </div>
    <label>
      <span>{t("net.curl.headers")}</span>
      <textarea class="mono small-area" bind:value={headersText} placeholder="Accept: application/json" spellcheck="false"></textarea>
    </label>
    {#if sendsBody}
      <label>
        <span>{t("net.curl.body")}</span>
        <textarea class="mono small-area" bind:value={bodyText} spellcheck="false"></textarea>
      </label>
    {/if}
    <button class="button" type="button" disabled={curlBusy || !url.trim()} onclick={runCurl}>
      {curlBusy ? t("net.running") : t("net.curl.run")}
    </button>
    <textarea class="mono out" readonly value={curlOut} aria-label={t("net.output")}></textarea>
    <small class="muted">{t("net.curl.hint")}</small>
  {:else if tool === "ping"}
    <div class="row">
      <select bind:value={pingKind} aria-label={t("net.ping.kind")}>
        <option value="tcp">{t("net.ping.kindTcp")}</option>
        <option value="icmp" disabled={!tailnet}>{t("net.ping.kindIcmp")}</option>
        <option value="tailscale" disabled={!tailnet}>{t("net.ping.kindTailscale")}</option>
      </select>
      <input
        type="text"
        bind:value={pingTarget}
        placeholder={pingKind === "tcp" ? "192.168.1.23:50891" : pingKind === "icmp" ? "2001:db8::1 / 1.1.1.1" : "iphone171 / 100.x.y.z"}
        autocapitalize="off"
        spellcheck="false"
      />
      <input class="count" type="number" min="1" max="100" bind:value={pingCount} aria-label={t("net.ping.count")} />
    </div>
    {#if pinging}
      <button class="button secondary" type="button" onclick={() => (stopPing = true)}>{t("net.stop")}</button>
    {:else}
      <button class="button" type="button" disabled={!pingTarget.trim()} onclick={runPing}>{t("net.ping.run")}</button>
    {/if}
    <textarea class="mono out" readonly value={pingOut} aria-label={t("net.output")}></textarea>
    <small class="muted">{t(pingKind === "tcp" ? "net.ping.hintTcp" : pingKind === "icmp" ? "net.ping.hintIcmp" : "net.ping.hintTailscale")}</small>
  {:else if tool === "path"}
    <input type="text" bind:value={pathTarget} placeholder="192.168.1.23:50891" autocapitalize="off" spellcheck="false" />
    {#if tracing}
      <button class="button secondary" type="button" onclick={() => (stopTrace = true)}>{t("net.stop")}</button>
    {:else}
      <button class="button" type="button" disabled={!pathTarget.trim()} onclick={runPath}>{t("net.path.run")}</button>
    {/if}
    <textarea class="mono out" readonly value={pathOut} aria-label={t("net.output")}></textarea>
  {:else}
    <div class="row">
      <select bind:value={ncProto} disabled={!!ncSession} aria-label={t("net.nc.proto")}>
        <option value="tcp">TCP</option>
        <option value="udp" disabled={!tailnet}>UDP</option>
      </select>
      <select bind:value={ncDir} disabled={!!ncSession} aria-label={t("net.nc.direction")}>
        <option value="connect">{t("net.nc.connect")}</option>
        <option value="listen" disabled={!tailnet || ncProto === "udp"}>{t("net.nc.listen")}</option>
      </select>
      <input
        type="text"
        bind:value={ncTarget}
        disabled={!!ncSession}
        placeholder={ncDir === "connect" ? "192.168.1.23:50891" : t("net.nc.portPlaceholder")}
        autocapitalize="off"
        spellcheck="false"
      />
    </div>
    <small class="muted">{tailnet ? t(ncProto === "udp" ? "net.nc.udpNote" : "net.nc.tcpNote") : `${t("net.nc.udpRelay")} ${t("net.nc.listenTailscaleOnly")}`}</small>
    {#if ncSession}
      <button class="button secondary" type="button" onclick={stopNc}>{t("net.stop")}</button>
    {:else}
      <button class="button" type="button" disabled={ncBusy || (ncDir === "connect" && !ncTarget.trim())} onclick={startNc}>
        {ncDir === "connect" ? t("net.nc.start") : t("net.nc.startListen")}
      </button>
    {/if}
    <textarea class="mono out" readonly value={ncText} aria-label={t("net.output")}></textarea>
    <form
      class="send"
      onsubmit={(e) => {
        e.preventDefault();
        void sendNc();
      }}
    >
      {#if ncConns.length > 1}
        <select bind:value={ncConn} aria-label={t("net.nc.toConn")}>
          {#each ncConns as c (c)}<option value={c}>#{c}</option>{/each}
        </select>
      {/if}
      <input
        type="text"
        class="mono"
        bind:value={ncMessage}
        disabled={ncConn === null}
        placeholder={ncMode === "hex" ? "de ad be ef" : t("net.nc.messagePlaceholder")}
        autocapitalize="off"
        spellcheck="false"
      />
      <select bind:value={ncMode} aria-label={t("net.nc.format")}>
        <option value="text">{t("net.nc.text")}</option>
        <option value="hex">hex</option>
      </select>
      {#if ncMode === "text"}
        <select bind:value={ncEnding} aria-label={t("net.nc.ending")}>
          <option value={"\n"}>\n</option>
          <option value={"\r\n"}>\r\n</option>
          <option value="">{t("net.nc.noEnding")}</option>
        </select>
      {/if}
      <button class="button small" type="submit" disabled={ncConn === null}>{t("net.nc.send")}</button>
    </form>
  {/if}
</section>

<style>
  .net {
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

  .row,
  .send {
    display: flex;
    gap: 8px;
  }

  .row input,
  .send input {
    flex: 1;
    min-width: 0;
  }

  /* A select narrows too, cutting its label short, before the row is
     wider than the screen. */
  .row select,
  .send select {
    min-width: 0;
  }

  input,
  select,
  textarea {
    min-height: var(--tap);
    padding: 0 10px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }

  .count {
    width: 4.5em;
    flex: 0 0 auto;
  }

  textarea {
    padding: 8px 10px;
    resize: vertical;
  }

  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.8rem;
  }

  .small-area {
    min-height: 64px;
  }

  .out {
    min-height: 220px;
    white-space: pre;
    overflow-wrap: normal;
    overflow-x: auto;
  }

  small {
    font-size: 0.82rem;
  }

  .button.small {
    min-height: var(--tap);
    padding: 0 14px;
  }

  .segmented {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(0, auto);
    margin: 0;
    padding: 2px;
    border: 0;
    border-radius: 9px;
    background: var(--segment-track);
  }

  .segmented label {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    min-height: 36px;
    border-radius: 7px;
    font-size: 0.85rem;
  }

  .segmented label > span {
    font-weight: 400;
  }

  .segmented input {
    position: absolute;
    inset: 0;
    opacity: 0;
    margin: 0;
    min-height: 0;
  }

  .segmented label:has(input:checked) {
    background: var(--segment-thumb);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.12);
  }

  .segmented label:has(input:checked) > span {
    font-weight: 600;
  }

  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
</style>
