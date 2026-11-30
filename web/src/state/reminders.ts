// Expiry reminders outside the page (docs/architecture.md section 10):
// an .ics file with one event per app expiry, and an iOS Shortcuts recipe
// that turns a line of text per app into Reminders.

import type { AppRecord, DeviceRecord } from "./types";

// --- .ics ---------------------------------------------------------------------

export interface IcsText {
  summary(app: AppRecord, device?: DeviceRecord): string;
  description(app: AppRecord, device?: DeviceRecord): string;
  alarm(app: AppRecord, daysBefore: number): string;
  calendarName: string;
}

export const ICS_TEXT_EN: IcsText = {
  summary: (app) => `${app.name} expires`,
  description: (app, device) =>
    `${app.name} ${app.version}`.trim() +
    (device?.name ? ` on ${device.name}` : "") +
    " stops opening at this time. Refresh it in Sideinstall Web before then.",
  alarm: (app, days) =>
    days > 0 ? `${app.name} expires in ${days} day${days === 1 ? "" : "s"}` : `${app.name} expires now`,
  calendarName: "Sideinstall Web",
};

export const ICS_TEXT_ZH_TW: IcsText = {
  summary: (app) => `${app.name} 到期`,
  description: (app, device) =>
    `${app.name} ${app.version}`.trim() +
    (device?.name ? `（${device.name}）` : "") +
    " 在這個時間之後就打不開了，請在那之前到 Sideinstall Web 續簽。",
  alarm: (app, days) => (days > 0 ? `${app.name} 再 ${days} 天到期` : `${app.name} 已到期`),
  calendarName: "Sideinstall Web",
};

export interface IcsOptions {
  /** Days before expiry for the alarm (StateV1.reminders.daysBefore). */
  daysBefore: number;
  /** For device names in the text. */
  devices?: readonly DeviceRecord[];
  /** Link in each event, e.g. "https://<site>/#refresh-all". */
  url?: string;
  text?: IcsText;
  /** DTSTAMP; defaults to now. */
  now?: Date;
}

/** Escapes a TEXT value (RFC 5545 section 3.3.11). */
export function escapeIcsText(s: string): string {
  return s
    .replace(/\\/g, "\\\\")
    .replace(/;/g, "\\;")
    .replace(/,/g, "\\,")
    .replace(/\r\n|\r|\n/g, "\\n");
}

const encoder = new TextEncoder();

/**
 * Folds a content line at 75 octets (RFC 5545 section 3.1), never inside a
 * UTF-8 sequence. Continuation lines start with one space.
 */
export function foldIcsLine(line: string): string {
  if (encoder.encode(line).length <= 75) return line;
  const parts: string[] = [];
  let current = "";
  let currentBytes = 0;
  let limit = 75;
  for (const ch of line) {
    const n = encoder.encode(ch).length;
    if (currentBytes + n > limit) {
      parts.push(current);
      current = "";
      currentBytes = 0;
      limit = 74; // the leading space takes one octet
    }
    current += ch;
    currentBytes += n;
  }
  parts.push(current);
  return parts.join("\r\n ");
}

/** UTC date-time in basic format: 20261207T093000Z. */
export function icsDateTime(d: Date): string {
  return d.toISOString().replace(/[-:]/g, "").replace(/\.\d{3}/, "");
}

/** FNV-1a, 32-bit: a short stable id without crypto. */
function fnv1a(s: string): string {
  let h = 0x811c9dc5;
  for (const b of encoder.encode(s)) {
    h ^= b;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}

/**
 * Stable per installed app (device + bundle id), so importing a newer file
 * moves the existing event instead of adding a second one.
 */
export function reminderUid(app: AppRecord): string {
  const id = app.bundleId.replace(/[^A-Za-z0-9.-]/g, "-");
  return `${fnv1a(app.deviceId)}-${id}@sideinstall-web`;
}

/** Grows with each refresh, so calendar apps take the newer copy of an event. */
function sequence(app: AppRecord): number {
  const t = Date.parse(app.refreshedAt || app.installedAt);
  if (!Number.isFinite(t)) return 0;
  return Math.max(0, Math.floor((t - Date.UTC(2024, 0, 1)) / 60_000));
}

function validDate(s: string): Date | null {
  const t = Date.parse(s);
  return Number.isFinite(t) ? new Date(t) : null;
}

/** Builds the calendar. Apps without a valid expiry are skipped. */
export function buildIcs(apps: readonly AppRecord[], opts: IcsOptions): string {
  const text = opts.text ?? ICS_TEXT_EN;
  const days = Math.max(0, Math.floor(opts.daysBefore));
  const stamp = icsDateTime(opts.now ?? new Date());
  const lines: string[] = [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//Sideinstall Web//Expiry reminders//EN",
    "CALSCALE:GREGORIAN",
    "METHOD:PUBLISH",
    `X-WR-CALNAME:${escapeIcsText(text.calendarName)}`,
  ];
  const sorted = apps
    .map((app) => ({ app, expires: validDate(app.expires) }))
    .filter((x): x is { app: AppRecord; expires: Date } => x.expires !== null)
    .sort((a, b) => a.expires.getTime() - b.expires.getTime());
  for (const { app, expires } of sorted) {
    const device = opts.devices?.find((d) => d.id === app.deviceId);
    lines.push(
      "BEGIN:VEVENT",
      `UID:${reminderUid(app)}`,
      `SEQUENCE:${sequence(app)}`,
      `DTSTAMP:${stamp}`,
      `DTSTART:${icsDateTime(expires)}`,
      "DURATION:PT30M",
      `SUMMARY:${escapeIcsText(text.summary(app, device))}`,
      `DESCRIPTION:${escapeIcsText(text.description(app, device))}`,
    );
    if (opts.url) lines.push(`URL:${opts.url}`);
    lines.push(
      "TRANSP:TRANSPARENT",
      "BEGIN:VALARM",
      "ACTION:DISPLAY",
      `DESCRIPTION:${escapeIcsText(text.alarm(app, days))}`,
      `TRIGGER:${days > 0 ? `-P${days}D` : "PT0S"}`,
      "END:VALARM",
      "END:VEVENT",
    );
  }
  lines.push("END:VCALENDAR");
  return lines.map(foldIcsLine).join("\r\n") + "\r\n";
}

export function icsBlob(ics: string): Blob {
  return new Blob([ics], { type: "text/calendar;charset=utf-8" });
}

export const ICS_FILE_NAME = "sideinstall-web-expiry.ics";

// --- iOS Shortcuts ------------------------------------------------------------

export const DEFAULT_SHORTCUT_NAME = "Sideinstall Reminders";

function localDateTime(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/**
 * The text handed to the shortcut: one line per app, "title|due", where due
 * is local time "YYYY-MM-DD HH:MM" (expiry minus daysBefore, never in the
 * past when the expiry is still ahead). Apps already expired are skipped.
 */
export function shortcutInput(
  apps: readonly AppRecord[],
  opts: { daysBefore: number; now?: Date; title?: (app: AppRecord) => string },
): string {
  const now = opts.now ?? new Date();
  const title = opts.title ?? ((app: AppRecord) => `Refresh ${app.name}`);
  const lines: string[] = [];
  for (const app of apps) {
    const expires = validDate(app.expires);
    if (!expires || expires <= now) continue;
    let due = new Date(expires.getTime() - Math.max(0, opts.daysBefore) * 86_400_000);
    if (due < now) due = now;
    lines.push(`${title(app).replace(/[|\r\n]+/g, " ")}|${localDateTime(due)}`);
  }
  return lines.join("\n");
}

/** Runs the user's shortcut with the text as input. */
export function shortcutRunUrl(text: string, shortcutName = DEFAULT_SHORTCUT_NAME): string {
  const q = (s: string) => encodeURIComponent(s);
  return `shortcuts://run-shortcut?name=${q(shortcutName)}&input=text&text=${q(text)}`;
}

/**
 * How to build the shortcut once, and the optional personal automation that
 * opens the site's refresh page on a schedule. Plain text with numbered steps.
 */
export function shortcutSetupText(
  locale: "zh-TW" | "en",
  opts: { siteUrl: string; shortcutName?: string; time?: string },
): string {
  const name = opts.shortcutName ?? DEFAULT_SHORTCUT_NAME;
  const refreshUrl = `${opts.siteUrl.replace(/#.*$/, "")}#refresh-all`;
  const time = opts.time ?? "09:00";
  if (locale === "zh-TW") {
    return [
      `建立捷徑「${name}」（只要做一次）：`,
      "1. 打開「捷徑」App，點右上角「+」新增捷徑，名稱設為「" + name + "」。",
      "2. 加入動作「分割文字」，輸入選「捷徑輸入」，分隔符號選「新行」。",
      "3. 加入動作「重複每一個項目」，對象是上一步的「分割後的文字」。",
      "4. 在重複裡面加入「分割文字」，輸入選「重複項目」，分隔符號選「自訂」，填「|」。",
      "5. 加入「從清單取得項目」，取「第一個項目」，這是提醒的標題。",
      "6. 再加入「從清單取得項目」，取「最後一個項目」，接著加入「從輸入取得日期」。",
      "7. 加入「加入新的提醒事項」，標題用第 5 步的結果，打開「提醒」並把日期設成第 6 步的日期。",
      "8. 在捷徑的詳細資訊裡，確認它接收「文字」。",
      "之後在 Sideinstall Web 點「加到提醒事項」，就會把每個 App 的續簽提醒寫進「提醒事項」。",
      "",
      "（選用）半自動續簽：",
      "1. 「捷徑」App →「自動化」→「+」→「特定時間」，時間設為 " + time + "，選「每天」，並選「立即執行」。",
      "2. 動作選「打開 URL」，網址填：" + refreshUrl,
      "3. 每天到了這個時間，iPhone 會打開 Sideinstall Web 的續簽頁；手機要解鎖，網頁才會開始續簽。",
    ].join("\n");
  }
  return [
    `Create the shortcut "${name}" (once):`,
    `1. Open the Shortcuts app, tap + to make a new shortcut, and name it "${name}".`,
    '2. Add "Split Text": input "Shortcut Input", separator "New Lines".',
    '3. Add "Repeat with Each" over the "Split Text" result.',
    '4. Inside the repeat, add "Split Text": input "Repeat Item", separator "Custom", enter "|".',
    '5. Add "Get Item from List": "First Item". This is the reminder title.',
    '6. Add "Get Item from List": "Last Item", then "Get Dates from Input".',
    '7. Add "Add New Reminder": title from step 5, turn on "Alert" and set it to the date from step 6.',
    '8. In the shortcut\'s details, make sure it receives "Text".',
    'Then tap "Add to Reminders" in Sideinstall Web: each app gets a refresh reminder in Reminders.',
    "",
    "(Optional) Semi-automatic refresh:",
    `1. Shortcuts > Automation > + > "Time of Day", ${time}, "Daily", and choose "Run Immediately".`,
    `2. Action: "Open URLs" with ${refreshUrl}`,
    "3. At that time the iPhone opens Sideinstall Web's refresh page; the phone must be unlocked for the refresh to run.",
  ].join("\n");
}
