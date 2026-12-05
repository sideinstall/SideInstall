// Messages between the UI thread and the engine Worker. Only plain,
// structured-cloneable data crosses this boundary.

import type { ConnectionSettings } from "../state/types";

/** A device the worker can open a session to. */
export interface DeviceTarget {
  /** DeviceRecord.id: sessions are cached by it. */
  deviceId: string;
  host: string;
  port: number;
  /** RPPairing plist, base64. */
  pairingFile: string;
}

export type EngineRequest = { id: number } & (
  | { method: "version"; params: Record<string, never> }
  | { method: "setVerbose"; params: { verbose: boolean } }
  | { method: "configureConnection"; params: { connection: ConnectionSettings } }
  | { method: "tailscaleStart"; params: Record<string, never> }
  | { method: "tailscaleStatus"; params: Record<string, never> }
  /** Fails every network connection now (the page's Cancel for a stuck operation). */
  | { method: "cancelNetwork"; params: Record<string, never> }
  | { method: "tailscaleSetExitNode"; params: { id: string } }
  | { method: "tailscalePing"; params: { addr: string } }
  | { method: "tcpPing"; params: { host: string; port: number; timeoutMs: number } }
  | { method: "netConnect"; params: { session: string; host: string; port: number; proto?: "tcp" | "udp" } }
  | { method: "icmpEcho"; params: { host: string; ttl: number; timeoutMs: number; seq: number } }
  | { method: "udpProbe"; params: { host: string; port: number; ttl: number; timeoutMs: number } }
  | { method: "netListen"; params: { session: string; port: number } }
  | { method: "netSend"; params: { session: string; conn: number; data: Uint8Array } }
  | { method: "netClose"; params: { session: string } }
  | {
      method: "httpDebug";
      params: { session: string; method: string; url: string; headers: [string, string][]; body: Uint8Array };
    }
  | { method: "inspectPairingFile"; params: { bytes: Uint8Array } }
  | { method: "generateTestPairingFile"; params: Record<string, never> }
  | { method: "s1Connect"; params: { bridgeUrl: string; host: string; port: number; bytes: Uint8Array } }
  /**
   * Another Relay: pairs through a relay given by its WebRTC link (a pairing
   * relay's QR code), on a connection of its own beside the page's.
   */
  | { method: "pairViaRelay"; params: { link: string; hostName: string; announce?: Announce } }
  /** Manual Relay: a new pairing identity and its mDNS packets, for `pairRaw`. */
  | { method: "pairPrepare"; params: { hostName: string; address: string; devicePort: number } }
  /** Manual Relay: pairs over the relay at host:port (socat), with the identity from `pairPrepare`. */
  | { method: "pairRaw"; params: { identity: string; host: string; port: number } }
  /** Direct: the page's own connection listens for the iPhone and sends the announcement. */
  | { method: "pairDirect"; params: { hostName: string; announce?: Announce } }
  /** The text of a QR code in a greyscale frame (one byte a pixel), or null. */
  | { method: "decodeQr"; params: { width: number; height: number; luma: Uint8Array } }
  | { method: "findPairingPort"; params: { host: string; hint: number } }
  | { method: "deviceConnect"; params: { target: DeviceTarget } }
  | { method: "deviceForget"; params: { deviceId: string } }
  | { method: "deviceListApps"; params: { target: DeviceTarget } }
  | { method: "deviceListProfiles"; params: { target: DeviceTarget } }
  | { method: "deviceRemoveProfile"; params: { target: DeviceTarget; uuid: string } }
  | {
      method: "appleSignIn";
      params: { state: string; email: string; password: string; anisetteServer: string };
    }
  | { method: "appleTeams"; params: { state: string } }
  | { method: "appleSignOut"; params: { state: string } }
  | { method: "appleCertificates"; params: { state: string; teamId: string } }
  | { method: "appleRevokeCertificate"; params: { state: string; teamId: string; serial: string } }
  /** The identifiers of the team's App IDs. */
  | { method: "appleAppIds"; params: { state: string; teamId: string } }
  | { method: "answerPrompt"; params: { promptId: number; answer: SecondFactorAnswer } }
  /** The main thread's answer to an `rtcOpen` event: the channel's port (transferred), or why not. */
  | { method: "rtcPort"; params: { requestId: number; port?: MessagePort; error?: string } }
  /** `text` as an SVG QR code, or null when it doesn't fit. */
  | { method: "encodeQr"; params: { text: string } }
  /** What the configured Wisp relay can do beyond connecting out. */
  | { method: "relayCaps"; params: Record<string, never> }
  /** The hosts the configured Wisp relay can reach (its PEERS); null without one. */
  | { method: "relayPeers"; params: Record<string, never> }
  /** How the configured Wisp relay, or the one at `link`, is set up (its STATUS). */
  | { method: "relayStatus"; params: { link?: string } }
  /** Where the page's connection (or the relay at `link`) and the page are, as the relay sees them. */
  | { method: "relayEndpoints"; params: { link?: string } }
  | { method: "inspectIpa"; params: { bytes: Uint8Array } }
  /** Each App ID's entitlement list: what its bundles ask for, what else could be added, and what this team can give. */
  | { method: "entitlementTable"; params: EntitlementTableRequest }
  | { method: "entitlementView"; params: EntitlementViewRequest }
  | { method: "fetchBytes"; params: { url: string; op: string } }
  /** IPA storage (WebDAV): one request; a body is sent in pieces with "store" progress. */
  | { method: "davSend"; params: { method: string; url: string; headers: [string, string][]; body?: Uint8Array; op?: string } }
  /** IPA storage (WebDAV): GET a file, with "download" progress; fails with code http_status unless 2xx. */
  | { method: "davGet"; params: { url: string; headers: [string, string][]; op?: string } }
  | { method: "fetchText"; params: { url: string } }
  | { method: "installApp"; params: { target: DeviceTarget; ipa: Uint8Array; request: InstallRequest; op: string } }
  /** Uploads and installs an IPA as it is, signed by its developer (no Apple ID). */
  | { method: "installAsIs"; params: { target: DeviceTarget; ipa: Uint8Array; name: string; op: string } }
  | { method: "refreshApp"; params: { target: DeviceTarget; request: RefreshRequest; op: string } }
);

export type EngineMethod = EngineRequest["method"];
export type ParamsOf<M extends EngineMethod> = Extract<EngineRequest, { method: M }>["params"];

export interface EngineError {
  message: string;
  code?: string;
  step?: string;
  /** appleCertificates-style JSON the error carries (e.g. the team's certificates). */
  certificates?: string;
  /** The latest siw-apple state, to save even though the call failed. */
  appleState?: string;
}

export type EngineResponse =
  | { type: "response"; id: number; ok: true; result: unknown }
  | { type: "response"; id: number; ok: false; error: EngineError };

/** A pairing identity for `pairRaw` (secret: it holds the key; keep it in memory) and its mDNS packets (base64). */
export interface PreparedPairing {
  identity: string;
  announce: string;
  goodbye: string;
}

/**
 * How a pairing sends its mDNS announcement. "broadcast": to the mDNS group
 * (224.0.0.251), from a relay that can send multicast. "unicast": to the
 * iPhone's own Wi-Fi address, port 5353, every second; iOS takes it from a
 * host on its subnet (the relay on another LAN machine, or on the iPhone
 * itself) while Settings is asking.
 */
export type AnnounceMode = "broadcast" | "unicast";

export interface Announce {
  mode: AnnounceMode;
  /** "unicast": the iPhone's Wi-Fi IPv4. */
  target?: string;
}

/**
 * The two ends of a connection as its relay sees them (STATUS `session`).
 * All null without a relay (tailscale-web) or with one that doesn't say.
 */
export interface Endpoints {
  /** There is a relay at all (false for tailscale-web or no connection). */
  relay: boolean;
  /** The relay's address on this connection: where an iPhone on that network connects. */
  relayIp: string | null;
  /** The address the page connects from. */
  peerIp: string | null;
  /** The prefix length of relayIp's network, when the relay lists its interfaces. */
  relayPrefix: number | null;
}

/** Progress of `pairViaRelay`, `pairRaw` and `pairDirect`, in order. */
export type PairingEvent =
  | { stage: "advertising"; helper?: string; hostName: string }
  | { stage: "device_connected"; deviceIp: string }
  | { stage: "code"; code: string }
  | { stage: "paired" };

/** Progress of a long operation, tagged with the caller's `op`. */
export interface ProgressEvent {
  stage: string;
  done?: number;
  total?: number | null;
  percent?: number;
  port?: number;
}

export type EngineEvent =
  | { type: "log"; line: string }
  | { type: "pairing"; event: PairingEvent }
  | { type: "progress"; op: string; event: ProgressEvent }
  | { type: "prompt"; promptId: number; prompt: SecondFactorPrompt }
  | { type: "tailscale"; event: TailscaleEvent }
  | { type: "net"; event: NetEvent }
  /** The worker needs a WebRTC data channel to the relay at `link`: answer with `rtcPort`. */
  | { type: "rtcOpen"; requestId: number; link: string };

/**
 * Settings › Network debug: what happens on a netcat session or a curl
 * request. `trace` is a curl -v line ("* …", "> …", "< …"); `data` came in
 * on connection `conn`; `accepted` is a new connection to a listener.
 */
export interface NetEvent {
  session: string;
  conn?: number;
  kind: "trace" | "data" | "accepted" | "closed";
  line?: string;
  data?: Uint8Array;
  /** Why a connection ended, when it failed. */
  error?: string;
}

/**
 * What one ICMP echo or UDP probe through the tailnet found (our
 * tailscale-web build, third_party/tailscale-web/internal/network/probe.go).
 */
export interface ProbeResult {
  /**
   * "reply": echo reply or data back; "time_exceeded": a router dropped it
   * (hop limit ran out); "port_unreachable": the destination answered
   * (traceroute reached it); "unreachable": another ICMP unreachable.
   */
  kind: "reply" | "time_exceeded" | "port_unreachable" | "unreachable" | "timeout" | "error";
  /** Who answered: the destination or the router; "" on a timeout. */
  from: string;
  rttMs: number;
  icmpType: number;
  icmpCode: number;
}

/** tailscale-web's ping: ICMP through the tailnet. */
export interface TailscalePingResult {
  alive: boolean;
  rttMs: number;
  nodeName: string;
  nodeIP: string;
  /** Direct UDP endpoint when there is a direct path, e.g. "203.0.113.5:41641". */
  endpoint: string;
  /** DERP region used when relayed, e.g. "tok". */
  derpRegionCode: string;
  err: string;
}

export interface TailscaleState {
  phase: "idle" | "loading" | "starting" | "needs-login" | "running" | "error";
  loginUrl?: string;
  backendState?: string;
  ipv4?: string;
  ipv6?: string;
  derpRegion?: string;
  error?: string;
}

/** From the worker: a login URL, a state change, or node state to save (secret). */
export interface TailscaleEvent {
  loginUrl?: string;
  state?: TailscaleState;
  nodeState?: Record<string, string>;
}

export interface PairingFileSummary {
  kind: "rppairing" | "composite" | "lockdown_only" | "pymobiledevice3" | "unknown" | "unreadable";
  usable: boolean;
  identifier?: string | null;
  hasAltIrk?: boolean;
  udid?: string | null;
  error?: string;
}

export interface S1Result {
  tunnel: { clientAddress: string; serverAddress: string; mtu: number; rsdPort: number };
  rsd: { uuid: string; protocolVersion: number; serviceCount: number; services: string[] };
}

export interface PairResult {
  /** Base64 of the RPPairing plist. Holds the host's private key. */
  pairingFile: string;
  identifier: string;
  hostName: string;
  hostAltIrk: string;
  deviceIp: string;
  device: { name: string; model: string; udid: string };
}

export interface DeviceInfo {
  host: string;
  port: number;
  udid: string | null;
  productType: string | null;
  osVersion: string | null;
  buildVersion: string | null;
  deviceClass: string | null;
  tunnel: S1Result["tunnel"];
  serviceCount: number;
  services: string[];
}

export interface DeviceApp {
  bundleId: string;
  name: string | null;
  version: string | null;
  build: string | null;
  path: string | null;
  signer: string | null;
  /** Its signature's entitlement keys, when the iPhone lists them. */
  entitlements?: string[] | null;
}

export interface ProfileSummary {
  valid: boolean;
  uuid?: string;
  name?: string;
  appIdName?: string;
  teamIds?: string[];
  teamName?: string;
  applicationIdentifier?: string;
  created?: string;
  expires?: string;
  /** Development certificates it allows (hex serials). */
  certSerials?: string[];
  /** The entitlement keys it allows. */
  entitlements?: string[] | null;
}

// ---- Apple (shapes from crates/siw-apple)

export interface TrustedNumber {
  id: number;
  display: string;
  /** A landline: offer a call, not a text. */
  calls_only?: boolean;
}

export type SecondFactorPrompt =
  | { kind: "trusted_device"; numbers: TrustedNumber[] }
  | { kind: "sms"; number: TrustedNumber }
  | { kind: "voice"; number: TrustedNumber }
  | { kind: "wrong_code" }
  /** Apple wouldn't send the code the chosen way: offer the others. */
  | { kind: "not_sent"; message: string; numbers: TrustedNumber[]; devices: boolean };

export type SecondFactorAnswer =
  | { kind: "code"; code: string }
  | { kind: "use_sms"; number_id: number }
  | { kind: "use_voice"; number_id: number }
  | { kind: "use_devices" }
  | { kind: "resend" }
  | { kind: "cancel" };

export interface AppleAccount {
  email: string;
  first_name: string;
  last_name: string;
  dsid: string;
}

export interface AppleTeam {
  id: string;
  name: string;
  kind: string;
  free: boolean;
}

export interface AppleCertificate {
  id: string;
  serial: string;
  name: string;
  machine_name: string;
  expires: string | null;
}

export interface SignInResult {
  state: string;
  account: AppleAccount;
  teams: AppleTeam[];
}

// ---- IPA and installs

export interface IpaBundle {
  path: string;
  kind: "app" | "app_extension" | "other";
  bundle_id: string;
  executable: string;
  entitlements: string | null;
  app_groups: string[];
  /** The team its current signature names, if signed. */
  team_id?: string | null;
  /** Its embedded.mobileprovision: whether the IPA installs as it is. */
  profile?: EmbeddedProfile | null;
}

/** What an IPA's own provisioning profile allows. */
export interface EmbeddedProfile {
  name: string | null;
  team_ids: string[];
  /** "TEAMID.com.example.app" or "TEAMID.*". */
  application_identifier: string | null;
  /** RFC 3339. */
  expires: string | null;
  /** UDIDs. */
  devices: string[];
  /** An enterprise profile: any device. */
  all_devices: boolean;
}

/**
 * What a team can do about a capability: "kept" (every development profile
 * has it), "enable" (the install turns it on), "needs_paid" (free accounts
 * can't have it), "manual" (needs setup this app doesn't do), "restricted"
 * (Apple's approval or Apple's own apps only), "app_groups" (group IDs:
 * whose they are decides), "unknown".
 */
export type CapabilityOutlook = "kept" | "enable" | "needs_paid" | "manual" | "restricted" | "app_groups" | "unknown";

/** One capability in an App ID's entitlement list on the install page. */
export interface EntitlementRow {
  /** Capability name; the page's choices name it so. */
  name: string;
  /** The entitlements it stands for: the ones its bundles name, or the one it would add. */
  entitlements: string[];
  /** Its bundles ask for it (on by default when grantable). */
  declared: boolean;
  outlook: CapabilityOutlook;
  /** This team can give it here. */
  grantable: boolean;
  /** Often added to apps that don't ask for it: shown outside the fold. */
  common: boolean;
}

/**
 * One capability of an installed app as the iPhone shows it (an app
 * without its IPA's entitlements): its App ID's profile and its signature.
 */
export interface SeenEntitlement {
  name: string;
  entitlements: string[];
  /** In its App ID's profile; null: no profile on the iPhone for it. */
  allowed: boolean | null;
  /** In its signature; null: the iPhone didn't say. */
  signed: boolean | null;
  /** Every development profile has it. */
  kept: boolean;
}

/** Per App ID: an id the page chooses, and the entitlement keys of its profile and of its signature. */
export type EntitlementViewRequest = { id: string; profile: string[] | null; signed: string[] | null }[];

export interface EntitlementTableRequest {
  /** Per App ID: an id the page chooses (its bundle path) and its bundles' entitlements XML. */
  appIds: { id: string; entitlements: (string | null)[] }[];
  freeTeam: boolean;
  /** The IPA's own identifiers are kept (its own app groups are the team's). */
  keepIds: boolean;
  mainBundleId: string;
  /** Every bundle's path (apps that read ALTAppGroups get a group). */
  paths: string[];
}

/** One App ID's choices: declared capabilities to leave out, others to add, by name. */
export interface EntitlementChoices {
  add: string[];
  drop: string[];
}

/** After installing: what came of a capability the IPA asked for (or the page added). */
export interface CapabilityResult {
  entitlement: string;
  name: string;
  outcome: "enabled" | "off" | "refused" | "needs_paid" | "manual" | "restricted" | "app_groups" | "unknown" | "missing";
  /** Apple's answer, for "refused". */
  detail?: string;
}

export interface IpaInfo {
  name: string;
  version: string;
  short_version: string;
  min_os: string | null;
  icon: string | null;
  bundles: IpaBundle[];
  /** FairPlay-encrypted (an App Store IPA). */
  encrypted?: boolean;
}

export interface InstallRequest {
  apple: string;
  teamId: string;
  deviceUdid: string;
  deviceName: string;
  certificate: { p12: string; password: string } | null;
  revokeSerial?: string | null;
  /** Bundle path → identifier from the previous install. */
  previous?: Record<string, string> | null;
  removeExtensions: boolean;
  /** Extensions without App IDs of their own: signed with the main app's profile. */
  shareMainProfile?: boolean;
  /** Every bundle keeps the IPA's own identifier (the team's own build). */
  keepBundleIds?: boolean;
  displayName?: string | null;
  /** Entitlement choices by the bundle path of each App ID's bundle. */
  entitlements?: Record<string, EntitlementChoices>;
  /** Capabilities only paid teams get aren't asked for. */
  freeAccount?: boolean;
}

export interface InstallResult {
  apple: string;
  certificate: {
    p12: string;
    password: string;
    serial: string;
    expires: string;
    machineName: string;
    new: boolean;
  };
  app: {
    bundleId: string;
    originalBundleId: string;
    name: string;
    version: string;
    appIds: { identifier: string; appIdId: string; expires: string | null }[];
    bundleIds: Record<string, string>;
    removedExtensions: string[];
    /** The extensions were signed with the main app's profile. */
    sharesMainProfile?: boolean;
    /** The IPA's own identifiers were kept. */
    keepsBundleIds?: boolean;
    /** The capabilities its entitlements asked for, and what came of them. */
    capabilities?: CapabilityResult[];
    expires: string | null;
    certSerial: string;
    icon: string | null;
  };
}

export interface RefreshRequest {
  apple: string;
  teamId: string;
  certSerial: string;
  /** More certificates it may have been signed with: one of them all must be on the team. */
  certSerials?: string[];
  appIds: { identifier: string }[];
}

export type RefreshResult =
  | { apple: string; expires: string | null; needsReinstall?: undefined }
  | { apple: string; needsReinstall: "certificate" | "app_id" };

export interface TailscaleStatus extends TailscaleState {
  exitNodeId?: string;
  acceptRoutes?: boolean;
  /** `tailscale status`-style text. */
  text?: string;
  /** hostName is what the node calls itself; dnsName is its tailnet machine name (MagicDNS), shown in the UI. */
  exitNodes: { id: string; hostName: string; dnsName: string; tailscaleIP: string; online: boolean; active: boolean }[];
  /** The tailnet's other nodes (empty until Tailscale runs). */
  peers: NetworkPeer[];
  /** Approved IPv4 subnet routes, to tell whether a LAN address is reachable. */
  subnetRoutes?: SubnetRoute[];
}

/** A subnet route on the tailnet: a LAN reachable through a subnet router. */
export interface SubnetRoute {
  /** IPv4 CIDR, e.g. "192.168.1.0/24". */
  prefix: string;
  /** Short name of the subnet router that serves it. */
  via: string;
}

/**
 * A host the page can pick as a device's address: a tailnet node (from
 * tailscale-web) or a host a Wisp relay reports (its PEERS).
 */
/** A Wisp relay's STATUS (no secrets). "pairing": it lets a page pair, nothing more. */
export interface RelayStatus {
  name?: string;
  version?: string;
  /** What the relay does for the page: "pair" (pairing only), "sign", "full" or "custom". */
  outbound?: string;
  /** Whom it serves: "self" (the device it runs on), "lan" or "custom". */
  inbound?: string;
  mode?: string;
  lan?: boolean;
  exit?: { kind: string; node?: string; online?: boolean };
  /** This session's two ends: the relay's address it came in on, and the page's. */
  session?: { relay_ip?: string; peer_ip?: string };
  /** It keeps IPAs for the page (lib/ipa-storage.ts, the relay's --store). */
  storage?: boolean;
}

export interface NetworkPeer {
  /** IPv4: a Tailscale 100.x.y.z, or a LAN address from a relay. */
  ip: string;
  /** Node name without the tailnet domain, e.g. "my-iphone". */
  name: string;
  /** OS as Tailscale reports it ("iOS" for iPhones and iPads, "tvOS", "macOS", …); "" when unknown. */
  os: string;
  online: boolean;
}

/** What each method resolves with. */
export interface EngineResults {
  version: string;
  setVerbose: null;
  configureConnection: null;
  tailscaleStart: TailscaleStatus;
  tailscaleStatus: TailscaleStatus;
  cancelNetwork: null;
  tailscaleSetExitNode: TailscaleStatus;
  tailscalePing: TailscalePingResult;
  /** Time to open (then close) a TCP connection. */
  tcpPing: { ms: number };
  netConnect: { conn: number; ms: number };
  icmpEcho: ProbeResult;
  udpProbe: ProbeResult;
  /** The page's own tailnet address and the port it listens on. */
  netListen: { address: string };
  netSend: null;
  netClose: null;
  httpDebug: { status: number; headers: [string, string][]; text: string; bytes: number };
  inspectPairingFile: PairingFileSummary;
  generateTestPairingFile: Uint8Array;
  s1Connect: S1Result;
  pairViaRelay: PairResult;
  pairPrepare: PreparedPairing;
  pairRaw: PairResult;
  pairDirect: PairResult;
  decodeQr: string | null;
  findPairingPort: number;
  deviceConnect: DeviceInfo;
  deviceForget: null;
  deviceListApps: DeviceApp[];
  deviceListProfiles: ProfileSummary[];
  deviceRemoveProfile: null;
  appleSignIn: SignInResult;
  appleTeams: { state: string; teams: AppleTeam[] };
  appleSignOut: string;
  appleCertificates: { state: string; certificates: AppleCertificate[] };
  appleRevokeCertificate: string;
  appleAppIds: { state: string; appIds: string[] };
  answerPrompt: null;
  rtcPort: null;
  encodeQr: string | null;
  relayCaps: { sockets: boolean };
  relayPeers: { source: string; peers: (NetworkPeer & { via?: string })[]; error?: string } | null;
  relayStatus: RelayStatus | null;
  relayEndpoints: Endpoints;
  inspectIpa: IpaInfo;
  entitlementTable: { id: string; rows: EntitlementRow[] }[];
  entitlementView: { id: string; rows: SeenEntitlement[] }[];
  fetchBytes: Uint8Array;
  davSend: { status: number; headers: [string, string][]; text: string };
  davGet: Uint8Array;
  fetchText: string;
  installApp: InstallResult;
  installAsIs: null;
  refreshApp: RefreshResult;
}
