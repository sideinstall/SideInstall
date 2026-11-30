// The pairing file made in this tab, kept in memory only (it holds a private
// key) so the S1 test page can use it right away. Lost on reload: the user
// downloads it. The encrypted vault (M3) replaces this.

export interface MadePairing {
  bytes: Uint8Array;
  fileName: string;
  deviceIp: string;
  deviceName: string;
  /** The dev bridge the pairing went through; S1 reuses it. */
  bridgeUrl: string;
}

export const pairingStore = $state<{ current: MadePairing | null }>({ current: null });
