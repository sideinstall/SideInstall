// Which iOS the iPhone running this page has, as far as the browser says.
// Wireless pairing (Settings › Privacy & Security › Developer Mode › "Pair
// with …") needs iOS 27; before that, a pairing file comes from a USB tool.

/** The first iOS with "Pair with …" in Developer Mode. */
export const WIRELESS_PAIRING_IOS = 27;

/**
 * The major iOS / iPadOS version from a user agent; null on other systems,
 * or when it can't be told.
 *
 * Safari's "Version/NN" is the one to read: it has matched the iOS version
 * for years (Safari 26 on iOS 26), while the "iPhone OS 18_6" part has been
 * frozen since iOS 26. Other iOS browsers (Chrome's CriOS, Firefox's FxiOS,
 * Edge, Opera) have no Version/; from their frozen OS part only versions
 * before 18 are certain. An iPad asking for desktop sites says "Macintosh",
 * with touch.
 */
export function iosMajor(userAgent: string, maxTouchPoints = 0): number | null {
  const ios = /\b(iPhone|iPad|iPod)\b/.test(userAgent) || (/\bMacintosh\b/.test(userAgent) && maxTouchPoints > 1);
  if (!ios) return null;
  const version = /\bVersion\/(\d+)/.exec(userAgent);
  if (version && !/\b(CriOS|FxiOS|EdgiOS|OPiOS|GSA)\//.test(userAgent)) return Number(version[1]);
  const os = /\bOS (\d+)_\d+/.exec(userAgent);
  if (os && Number(os[1]) < 18) return Number(os[1]);
  return null;
}

/** This browser's iOS version (iosMajor of its user agent). */
export function thisIos(): number | null {
  return typeof navigator === "undefined" ? null : iosMajor(navigator.userAgent, navigator.maxTouchPoints ?? 0);
}
