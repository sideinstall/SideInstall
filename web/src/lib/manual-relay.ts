// Wireless Pair › Manual Relay: the two jobs on the iPhone's network done by hand on
// another device (an iPhone with apps that can do it, say): send the page's
// mDNS announcement over and over, and join the page's connection to the
// iPhone's with socat. What the page shows for that.

/** The mDNS group and port the announcement goes to. */
export const MDNS_IPV4 = "224.0.0.251";
export const MDNS_IPV6 = "ff02::fb";
export const MDNS_PORT = 5353;

/** Where the iPhone connects: the port in the announcement. */
export const RELAY_DEVICE_PORT = 50890;
/** Where the page connects. */
export const RELAY_PAGE_PORT = 50891;

/** Bytes as hex, two digits each, spaced. */
export function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join(" ");
}

export function base64ToBytes(text: string): Uint8Array {
  return Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
}

/**
 * The socat line for the relay: wait for the page on `pagePort`, then for
 * the iPhone on `devicePort`, and join them. The page has to connect first
 * (it does when pairing starts); socat ends after one pairing.
 */
export function socatCommand(pagePort: number, devicePort: number, pageIpv6 = false, deviceIpv6 = false): string {
  const listen = (v6: boolean, port: number) => `${v6 ? "TCP6" : "TCP4"}-LISTEN:${port},reuseaddr`;
  return `socat ${listen(pageIpv6, pagePort)} ${listen(deviceIpv6, devicePort)}`;
}
