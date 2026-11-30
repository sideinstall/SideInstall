import { describe, expect, it } from "vitest";
import {
  buildIcs,
  escapeIcsText,
  foldIcsLine,
  ICS_TEXT_ZH_TW,
  icsDateTime,
  reminderUid,
  shortcutInput,
  shortcutRunUrl,
  shortcutSetupText,
} from "./reminders";
import type { AppRecord, DeviceRecord } from "./types";

function app(partial: Partial<AppRecord>): AppRecord {
  return {
    bundleId: "com.example.app.TEAM",
    originalBundleId: "com.example.app",
    name: "Example",
    version: "1.0",
    deviceId: "00008110-000A1B2C3D4E5F6A",
    appIds: [],
    removedExtensions: [],
    expires: "2026-12-07T09:30:00Z",
    certSerial: "S",
    origin: { kind: "file", fileName: "x.ipa" },
    installedAt: "2026-11-30T09:30:00Z",
    refreshedAt: "2026-11-30T09:30:00Z",
    ...partial,
  };
}

const device: DeviceRecord = {
  id: "00008110-000A1B2C3D4E5F6A",
  name: "My iPhone",
  model: "iPhone15,2",
  udid: "00008110-000A1B2C3D4E5F6A",
  host: "100.64.0.2",
  pairingPort: 49152,
  pairingFile: "",
  hostUuid: "",
  addedAt: "2026-11-01T00:00:00Z",
};

/** Undoes folding: CRLF followed by one space joins lines. */
function unfold(ics: string): string[] {
  return ics.replace(/\r\n /g, "").split("\r\n");
}

describe("ics", () => {
  it("escapes TEXT values", () => {
    expect(escapeIcsText("a,b;c\\d\ne\r\nf")).toBe("a\\,b\\;c\\\\d\\ne\\nf");
  });

  it("folds at 75 octets without splitting UTF-8 characters", () => {
    const line = "DESCRIPTION:" + "續簽".repeat(40);
    const folded = foldIcsLine(line);
    const parts = folded.split("\r\n");
    expect(parts.length).toBeGreaterThan(1);
    const enc = new TextEncoder();
    for (const p of parts) expect(enc.encode(p).length).toBeLessThanOrEqual(75);
    for (const p of parts.slice(1)) expect(p.startsWith(" ")).toBe(true);
    expect(folded.replace(/\r\n /g, "")).toBe(line);
    // No replacement characters: every part is valid UTF-8 on its own.
    for (const p of parts) expect(new TextDecoder("utf-8", { fatal: true }).decode(enc.encode(p))).toBe(p);
    expect(foldIcsLine("SHORT:x")).toBe("SHORT:x");
  });

  it("formats UTC date-times", () => {
    expect(icsDateTime(new Date("2026-12-07T09:30:05.123Z"))).toBe("20261207T093005Z");
  });

  it("builds one VEVENT per app with a VALARM, sorted by expiry", () => {
    const apps = [
      app({ name: "Later, Inc; app", bundleId: "b.TEAM", expires: "2026-12-09T00:00:00Z" }),
      app({ name: "Sooner", bundleId: "a.TEAM" }),
      app({ name: "No date", bundleId: "c.TEAM", expires: "garbage" }),
    ];
    const ics = buildIcs(apps, {
      daysBefore: 2,
      devices: [device],
      url: "https://sideinstall.example/#refresh-all",
      now: new Date("2026-11-30T12:00:00Z"),
    });
    expect(ics.endsWith("\r\n")).toBe(true);
    expect(ics.split("\r\n").every((l) => new TextEncoder().encode(l).length <= 75)).toBe(true);
    const lines = unfold(ics);
    expect(lines[0]).toBe("BEGIN:VCALENDAR");
    expect(lines).toContain("VERSION:2.0");
    expect(lines.filter((l) => l === "BEGIN:VEVENT")).toHaveLength(2);
    expect(lines.filter((l) => l === "BEGIN:VALARM")).toHaveLength(2);
    expect(lines.filter((l) => l === "TRIGGER:-P2D")).toHaveLength(2);
    const summaries = lines.filter((l) => l.startsWith("SUMMARY:"));
    expect(summaries).toEqual(["SUMMARY:Sooner expires", "SUMMARY:Later\\, Inc\\; app expires"]);
    expect(lines).toContain("DTSTART:20261207T093000Z");
    expect(lines).toContain("DTSTAMP:20261130T120000Z");
    expect(lines).toContain("URL:https://sideinstall.example/#refresh-all");
    expect(lines.find((l) => l.startsWith("DESCRIPTION:Sooner"))).toContain("on My iPhone");
    expect(lines[lines.length - 2]).toBe("END:VCALENDAR");
  });

  it("uses stable UIDs and a growing SEQUENCE", () => {
    const a = app({});
    const refreshed = app({ refreshedAt: "2026-12-06T09:30:00Z", expires: "2026-12-13T09:30:00Z" });
    expect(reminderUid(a)).toBe(reminderUid(refreshed));
    expect(reminderUid(a)).toMatch(/^[0-9a-f]{8}-com\.example\.app\.TEAM@sideinstall-web$/);
    expect(reminderUid(app({ deviceId: "other" }))).not.toBe(reminderUid(a));
    const seq = (x: AppRecord) =>
      Number(unfold(buildIcs([x], { daysBefore: 1 })).find((l) => l.startsWith("SEQUENCE:"))!.slice(9));
    expect(seq(refreshed)).toBeGreaterThan(seq(a));
  });

  it("supports zh-TW text and an alarm at expiry", () => {
    const lines = unfold(buildIcs([app({})], { daysBefore: 0, text: ICS_TEXT_ZH_TW }));
    expect(lines).toContain("SUMMARY:Example 到期");
    expect(lines).toContain("TRIGGER:PT0S");
  });
});

describe("shortcuts", () => {
  it("builds one title|due line per future expiry", () => {
    const now = new Date("2026-12-01T00:00:00Z");
    const text = shortcutInput(
      [
        app({ name: "A|B", expires: "2026-12-07T09:30:00Z" }),
        app({ name: "Old", expires: "2026-11-01T00:00:00Z" }),
        app({ name: "Soon", expires: "2026-12-01T12:00:00Z" }),
      ],
      { daysBefore: 1, now },
    );
    const lines = text.split("\n");
    expect(lines).toHaveLength(2);
    expect(lines[0]).toMatch(/^Refresh A B\|\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
    // Due date clamped to now when the alarm time has passed.
    const due = lines[1].split("|")[1];
    const pad = (n: number) => String(n).padStart(2, "0");
    expect(due).toBe(
      `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}:${pad(now.getMinutes())}`,
    );
  });

  it("makes a run-shortcut URL and setup text", () => {
    const url = shortcutRunUrl("Refresh A|2026-12-06 09:30\nRefresh B|2026-12-07 10:00");
    expect(url.startsWith("shortcuts://run-shortcut?name=Sideinstall%20Reminders&input=text&text=")).toBe(true);
    expect(decodeURIComponent(url.split("&text=")[1])).toContain("\n");
    const en = shortcutSetupText("en", { siteUrl: "https://sideinstall.example/#apps" });
    expect(en).toContain("https://sideinstall.example/#refresh-all");
    expect(shortcutSetupText("zh-TW", { siteUrl: "https://sideinstall.example/" })).toContain("捷徑");
  });
});
