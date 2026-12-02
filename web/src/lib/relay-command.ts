// How to run a relay for Sideinstall Web, for the choices the page offers
// (the relay helper): what it does for the page and whom it serves. The
// rest (--out full, --ice) is for people who run it by hand.

/** What the relay does for the page: pair and install (sign), or pair only. */
export type RelayPurpose = "sign" | "pair";
/** Whom it serves: the device it runs on (self), or an iPhone on its LAN. */
export type RelayTarget = "self" | "lan";
/**
 * How the App it runs in keeps it running while Safari is in front, which
 * each iOS App does its own way (relay.sh's --keepalive, not wispproxy's):
 * iSH reads its location in the background; none for a computer, or an iPad
 * with the App and Safari side by side in multiple windows. The others
 * (a-Shell, Minis, Scriptable, …) aren't done yet.
 */
export type Keepalive = "ish" | "none";

/** The command-line options for a choice; none for the defaults (sign, lan). */
export function relayArgs(purpose: RelayPurpose, target: RelayTarget): string[] {
  const args: string[] = [];
  if (purpose === "pair") args.push("--out", "pair");
  if (target === "self") args.push("--in", "self");
  return args;
}

/**
 * The one line that downloads and runs it on Linux or macOS (site: the
 * published site, no trailing /), and in an App on the device such as iSH,
 * which has wget but not curl: with --keepalive ish wget, and for the
 * device itself without one (a Mac, or iSH beside Safari on an iPad) curl
 * or else wget.
 */
export function unixCommand(site: string, purpose: RelayPurpose, target: RelayTarget, keepalive: Keepalive = "none"): string {
  const args = relayArgs(purpose, target);
  if (keepalive !== "none") args.push("--keepalive", keepalive);
  const url = `${site}/relay.sh`;
  const fetch =
    keepalive === "ish" ? `wget -qO- ${url}` : target === "self" ? `(curl -fsSL ${url} || wget -qO- ${url})` : `curl -fsSL ${url}`;
  return `${fetch} | sh${args.length ? ` -s -- ${args.join(" ")}` : ""}`;
}

const RELEASES = "https://github.com/sideinstall/WISPProxy/releases/latest/download";

/** The Windows program: the same file under a name that pairs only, double-clicked. */
export function windowsAsset(purpose: RelayPurpose): string {
  return `${RELEASES}/wispproxy-lite-windows-x86_64${purpose === "pair" ? "-pair" : ""}.exe`;
}

/** The Swift relay's source with its first two settings set to the choice; the source as it is if they aren't there. */
export function swiftWithSettings(source: string, purpose: RelayPurpose, target: RelayTarget): string {
  return source
    .replace(/^let chosenOutbound = Outbound\.\w+$/m, `let chosenOutbound = Outbound.${purpose}`)
    .replace(/^let chosenInbound = Inbound\.[^\n]*$/m, `let chosenInbound = Inbound.${target === "self" ? "thisDevice" : "lan"}`);
}
