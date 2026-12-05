// The app's persistent state (docs/code-architecture.md §6). Everything the
// user would lose by clearing site data lives here, and the export file is
// exactly this object. Secret fields are marked; the vault encrypts the
// whole state at rest once a passphrase is set.
//
// CONTRACT: the UI, the state store and the engine calls all use these
// shapes. Add fields freely; renaming or removing one needs a migration in
// state/store.ts.

import type { StorageSetting } from "../lib/ipa-storage";
import type { SettingsV1 } from "./settings";

export type ConnectionMode = "wisp" | "tailscale";

export interface ConnectionSettings {
  mode: ConnectionMode;
  /**
   * "wisp": a Wisp relay (Mode B): wss://relay.tailnet-name.ts.net/wisp/, a
   * WebRTC link from one (#/settings?relay=…&rtc=…), or in development the
   * local one (wispproxy --dev), ws://192.168.1.10:8790/wisp/.
   */
  wispUrl: string;
  /** "tailscale": Mode A. */
  tailscale: {
    /** Control server; empty = Tailscale's. */
    controlUrl: string;
    /** Exit node or subnet router that reaches the iPhone's LAN; empty = none. */
    exitNode: string;
    /** Node state from tailscale-web (secret: it holds the node key). */
    nodeState?: Record<string, string>;
    /** Disconnected in Settings: don't rejoin on load until Connect (the login is kept). */
    disconnected?: boolean;
  };
}

export interface DeviceRecord {
  /** The iPhone's UDID when known, else the pairing file's identifier. */
  id: string;
  name: string;
  model: string;
  udid: string;
  /** Last address that worked: LAN IP or tailnet IP. */
  host: string;
  /** Last RemotePairing port that answered (usually 49152). */
  pairingPort: number;
  /** RPPairing plist, base64. SECRET. */
  pairingFile: string;
  /** Our host's altIRK from pairing (base64), to re-advertise later. SECRET. */
  hostAltIrk?: string;
  /** iOS 27.2+ wants one RemoteXPC host UUID per host install. */
  hostUuid: string;
  addedAt: string;
  /** Email of the Apple ID that signs installs to it; none = the default one. */
  appleId?: string;
  /**
   * The page runs on this device (it was paired through the page's relay
   * from this device's own address): its address follows the connection
   * (lib/device-host.ts), `host` is the fallback.
   */
  thisDevice?: boolean;
}

export interface CertificateRecord {
  serial: string;
  /** RFC 3339. */
  expires: string;
  machineName: string;
  /** PKCS#12 with the private key, base64, password `p12Password`. SECRET. */
  p12: string;
  p12Password: string;
}

export interface AppleRecord {
  email: string;
  name: string;
  teamId: string;
  teamName: string;
  freeAccount: boolean;
  /** siw_apple::AppleState as JSON text. SECRET. */
  engineState: string;
  certificate: CertificateRecord | null;
}

export interface AppIdRecord {
  /** Bundle identifier as installed (with our team suffix). */
  identifier: string;
  /** Apple's App ID id, for profiles. */
  appIdId: string;
  /** RFC 3339; free accounts' App IDs last 7 days. */
  expires: string | null;
}

export type IpaOrigin =
  | { kind: "url"; url: string }
  | { kind: "file"; fileName: string }
  | { kind: "source"; sourceUrl: string; appBundleId: string; versionUrl: string }
  /** Found on the iPhone, installed by another sideloader: there's no IPA to reinstall. */
  | { kind: "device" };

export interface AppRecord {
  /** Installed bundle id (the main App ID's identifier). */
  bundleId: string;
  /** The IPA's own main bundle id. */
  originalBundleId: string;
  name: string;
  version: string;
  deviceId: string;
  /** Main app first, then the extensions kept. */
  appIds: AppIdRecord[];
  removedExtensions: string[];
  /** Its extensions have no App IDs of their own: they use the main app's profile. */
  sharesMainProfile?: boolean;
  /** It kept the IPA's own identifiers (the team's own build), no team ID appended. */
  keepsBundleIds?: boolean;
  /**
   * Installed as it was, with its developer's signature and profile: no App
   * IDs, no certificate of ours, and no refresh here.
   */
  asIs?: boolean;
  /**
   * The capabilities its entitlements asked for at the last install, and
   * what came of them ("enabled", or why it goes without).
   */
  capabilities?: { name: string; outcome: string; detail?: string }[];
  /** Bundle path → installed identifier, for each bundle it kept. */
  bundleIds?: Record<string, string>;
  /**
   * The bundles it kept (main app first) and their entitlements XML, so the
   * Apps page can list each App ID's entitlements. Older records: none.
   */
  bundleEntitlements?: { path: string; name: string; xml: string | null }[];
  /** The entitlement choices of the last install, by App ID bundle path (lib/entitlement-plan.ts). */
  entitlementChoices?: Record<string, { add: string[]; drop: string[] }>;
  /** RFC 3339: the earliest profile expiry. */
  expires: string;
  /** Serial of the certificate it was signed with (profile-only refresh needs it). */
  certSerial: string;
  /**
   * Found on the iPhone: other certificates it may have been signed with
   * (its profile allows several, and the iPhone doesn't say which one).
   */
  certSerials?: string[];
  /** Email of the Apple ID it was signed with: refreshes use that one. Older records: none (the current one). */
  appleId?: string;
  origin: IpaOrigin;
  /**
   * Its IPA, kept in this browser (installed from a file;
   * state/ipa-store.ts) so a reinstall doesn't ask for the file again.
   */
  keptIpa?: { id: string; size: number };
  /**
   * Its IPA in the IPA storage (lib/ipa-storage.ts): the file's name in
   * the folder, and its bytes. A reinstall takes it from there.
   */
  storedIpa?: { name: string; size: number };
  /** Small PNG as a data: URL. */
  icon?: string;
  installedAt: string;
  refreshedAt: string;
  /** Source release track ("stable", "nightly", …) to follow for updates. */
  channel?: string;
}

export interface SourceRecord {
  url: string;
  name: string;
  /** RFC 3339 of the last successful fetch. */
  fetchedAt?: string;
  /** Last fetched JSON, to show offline. */
  cache?: unknown;
}

export interface StateV1 {
  version: 1;
  settings: SettingsV1;
  connection: ConnectionSettings;
  devices: DeviceRecord[];
  /** The device installs go to. */
  currentDeviceId: string | null;
  /** The Apple IDs signed in here (Devices › Apple ID), in the order added. */
  appleAccounts: AppleRecord[];
  /** The one new installs use (its email); null when there's none. */
  currentAppleId: string | null;
  /**
   * siw-apple state from a sign-in that hasn't finished (it holds the
   * anisette identity a retry must reuse). SECRET.
   */
  appleDraft?: string;
  apps: AppRecord[];
  sources: SourceRecord[];
  reminders: {
    /** Days before expiry for the .ics alarm. */
    daysBefore: number;
  };
  /** Where IPAs are kept to reinstall apps (lib/ipa-storage.ts); none: off. */
  storage?: StorageSetting;
}
