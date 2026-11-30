import { describe, expect, it, vi } from "vitest";
import {
  compareVersions,
  fetchSource,
  findUpdates,
  latestVersion,
  parseSource,
  SourceError,
  sortVersions,
  toSourceRecord,
  type SourceVersion,
} from "./sources";
import type { AppRecord } from "./types";

const ALTSTORE_V2 = {
  name: "Example Source",
  identifier: "com.example.source",
  sourceURL: "https://example.com/apps.json",
  iconURL: "icon.png",
  apps: [
    {
      name: "Delta",
      bundleIdentifier: "com.rileytestut.Delta",
      developerName: "Riley Testut",
      localizedDescription: "Emulator",
      iconURL: "https://cdn.example.com/delta.png",
      screenshots: [{ imageURL: "https://cdn.example.com/s1.png", width: 1, height: 2 }, "https://cdn.example.com/s2.png"],
      versions: [
        {
          version: "1.6.2",
          buildVersion: "34",
          date: "2025-01-10T00:00:00Z",
          downloadURL: "https://cdn.example.com/delta-1.6.2.ipa",
          size: 46_000_000,
          minOSVersion: "14.0",
          sha256: "ABCDEF",
        },
        {
          version: "1.6.10",
          date: "2025-06-01",
          downloadURL: "https://cdn.example.com/delta-1.6.10.ipa",
          size: 47_000_000,
          minOSVersion: "17.0",
        },
        { version: "", downloadURL: "https://cdn.example.com/broken.ipa" },
      ],
    },
  ],
};

const LEGACY = {
  name: "Legacy",
  apps: [
    {
      name: "Old App",
      bundleIdentifier: "com.example.old",
      version: "2.0",
      versionDate: "2020-01-01",
      versionDescription: "Notes",
      downloadURL: "https://example.com/old.ipa",
      size: "1234",
      screenshotURLs: ["https://example.com/a.png"],
    },
  ],
};

const SIDESTORE = {
  name: "SideStore Team Picks",
  identifier: "com.SideStore.SideStore",
  apps: [
    {
      name: "SideStore",
      bundleIdentifier: "com.SideStore.SideStore",
      releaseChannels: [
        {
          track: "stable",
          releases: [{ version: "0.5.10", date: "2025-05-01", downloadURL: "https://example.com/ss-0.5.10.ipa" }],
        },
        {
          track: "Nightly",
          releases: [
            { version: "0.6.0-nightly.2025.06.01", downloadURL: "https://example.com/ss-n1.ipa" },
            { version: "0.6.0-nightly.2025.06.15", downloadURL: "https://example.com/ss-n2.ipa" },
          ],
        },
      ],
    },
  ],
};

function app(partial: Partial<AppRecord>): AppRecord {
  return {
    bundleId: "com.rileytestut.Delta.TEAM",
    originalBundleId: "com.rileytestut.Delta",
    name: "Delta",
    version: "1.6.2",
    deviceId: "dev1",
    appIds: [],
    removedExtensions: [],
    expires: "2026-12-07T00:00:00Z",
    certSerial: "S",
    origin: { kind: "file", fileName: "delta.ipa" },
    installedAt: "2026-11-30T00:00:00Z",
    refreshedAt: "2026-11-30T00:00:00Z",
    ...partial,
  };
}

describe("compareVersions", () => {
  it.each([
    ["1.10", "1.9", 1],
    ["1.0", "1.0.0", 0],
    ["v2", "2", 0],
    ["1.2.3", "1.2.3.1", -1],
    ["1.0b2", "1.0", -1],
    ["1.0-beta.2", "1.0-beta.10", -1],
    ["1.0-rc1", "1.0-beta5", 1],
    ["1.0-alpha", "1.0-beta", -1],
    ["1.0-nightly.1", "1.0-alpha", -1],
    ["2.0 (45)", "2.0", 0],
    ["1.0+build.5", "1.0", 0],
    ["0.6.0-nightly.2025.06.15", "0.6.0-nightly.2025.06.01", 1],
    ["0.6.0-nightly.2025.06.15", "0.5.10", 1],
    ["2024.10.1", "2024.9.30", 1],
  ])("%s vs %s", (a, b, expected) => {
    expect(Math.sign(compareVersions(a, b))).toBe(expected);
    expect(Math.sign(compareVersions(b, a))).toBe(-expected || 0);
  });

  it("sorts newest first and keeps source order for ties", () => {
    const v = (version: string, url: string): SourceVersion => ({ version, downloadURL: url });
    const sorted = sortVersions([v("1.0", "a"), v("1.2", "b"), v("1.0.0", "c"), v("1.1b1", "d")]);
    expect(sorted.map((x) => x.downloadURL)).toEqual(["b", "d", "a", "c"]);
  });
});

describe("parseSource", () => {
  it("parses AltStore v2 sources, resolves relative URLs and skips bad versions", () => {
    const s = parseSource(ALTSTORE_V2, "https://example.com/apps.json");
    expect(s.name).toBe("Example Source");
    expect(s.identifier).toBe("com.example.source");
    expect(s.iconURL).toBe("https://example.com/icon.png");
    expect(s.apps).toHaveLength(1);
    const delta = s.apps[0];
    expect(delta.developerName).toBe("Riley Testut");
    expect(delta.screenshotURLs).toEqual(["https://cdn.example.com/s1.png", "https://cdn.example.com/s2.png"]);
    // Newest first, regardless of source order.
    expect(delta.versions.map((v) => v.version)).toEqual(["1.6.10", "1.6.2"]);
    expect(delta.versions[1]).toMatchObject({ buildVersion: "34", size: 46_000_000, sha256: "abcdef", minOSVersion: "14.0" });
    expect(s.warnings.some((w) => w.includes("skipped version #3"))).toBe(true);
  });

  it("reads legacy app-level version fields", () => {
    const s = parseSource(LEGACY);
    expect(s.apps[0].versions).toEqual([
      {
        version: "2.0",
        date: "2020-01-01",
        downloadURL: "https://example.com/old.ipa",
        size: 1234,
        localizedDescription: "Notes",
      },
    ]);
    expect(s.apps[0].screenshotURLs).toEqual(["https://example.com/a.png"]);
  });

  it("reads SideStore release channels", () => {
    const s = parseSource(SIDESTORE);
    const ss = s.apps[0];
    expect(Object.keys(ss.channels).sort()).toEqual(["nightly", "stable"]);
    expect(ss.versions[0].version).toBe("0.5.10"); // stable is the default track
    expect(ss.channels.nightly[0].version).toBe("0.6.0-nightly.2025.06.15");
    expect(latestVersion(ss, { channel: "nightly" })?.downloadURL).toBe("https://example.com/ss-n2.ipa");
    expect(latestVersion(ss, { channel: "unknown" })?.version).toBe("0.5.10");
  });

  it("accepts channels as an object keyed by track", () => {
    const s = parseSource({
      apps: [
        {
          name: "X",
          bundleIdentifier: "x",
          releaseChannels: { beta: [{ version: "2", downloadURL: "https://e.com/2.ipa" }] },
        },
      ],
    });
    expect(s.apps[0].channels.beta[0].version).toBe("2");
    expect(s.apps[0].versions[0].version).toBe("2");
  });

  it("skips broken apps and duplicates but keeps the rest", () => {
    const s = parseSource({
      apps: [
        null,
        { name: "No id" },
        { name: "A", bundleIdentifier: "a", version: 3, downloadURL: "https://e.com/a.ipa" },
        { name: "A again", bundleIdentifier: "a", version: "4", downloadURL: "https://e.com/a4.ipa" },
        { name: "No URL", bundleIdentifier: "b", version: "1", downloadURL: "ftp://e.com/b.ipa" },
      ],
    });
    expect(s.apps.map((a) => a.bundleIdentifier)).toEqual(["a", "b"]);
    expect(s.apps[0].versions[0].version).toBe("3");
    expect(s.apps[1].versions).toEqual([]);
    expect(s.warnings.length).toBeGreaterThanOrEqual(4);
  });

  it("rejects non-sources", () => {
    expect(() => parseSource({ name: "x" })).toThrow(SourceError);
    expect(() => parseSource([])).toThrow(SourceError);
    expect(() => parseSource(null)).toThrow(SourceError);
  });

  it("filters by OS version", () => {
    const delta = parseSource(ALTSTORE_V2, "https://example.com/apps.json").apps[0];
    expect(latestVersion(delta, { osVersion: "16.7" })?.version).toBe("1.6.2");
    expect(latestVersion(delta, { osVersion: "18.1" })?.version).toBe("1.6.10");
    expect(latestVersion(delta, { osVersion: "13.0" })).toBeUndefined();
  });
});

describe("findUpdates", () => {
  const sources = [
    { url: "https://example.com/apps.json", source: parseSource(ALTSTORE_V2, "https://example.com/apps.json") },
    { url: "https://sidestore.io/apps.json", source: parseSource(SIDESTORE) },
  ];

  it("finds newer versions by original bundle id", () => {
    const updates = findUpdates([app({}), app({ version: "1.6.10", deviceId: "dev2" })], sources);
    expect(updates).toHaveLength(1);
    expect(updates[0].latest.version).toBe("1.6.10");
    expect(updates[0].current).toBe("1.6.2");
    expect(updates[0].sourceUrl).toBe("https://example.com/apps.json");
  });

  it("follows the app's channel and the device's iOS version", () => {
    const ss = app({
      bundleId: "com.SideStore.SideStore.TEAM",
      originalBundleId: "com.SideStore.SideStore",
      name: "SideStore",
      version: "0.5.10",
      channel: "nightly",
      origin: {
        kind: "source",
        sourceUrl: "https://sidestore.io/apps.json",
        appBundleId: "com.SideStore.SideStore",
        versionUrl: "https://example.com/ss-0.5.10.ipa",
      },
    });
    const updates = findUpdates([ss, app({})], sources, { osVersions: { dev1: "16.0" } });
    expect(updates.map((u) => [u.app.name, u.latest.version])).toEqual([["SideStore", "0.6.0-nightly.2025.06.15"]]);
    // Same app on the stable track: no update.
    expect(findUpdates([{ ...ss, channel: undefined }], sources)).toEqual([]);
  });

  it("uses stored source caches", () => {
    const updates = findUpdates([app({})], [
      { url: "https://example.com/apps.json", name: "Example", cache: ALTSTORE_V2 },
      { url: "https://broken.example/apps.json", name: "Broken", cache: { nope: true } },
      { url: "https://never.example/apps.json", name: "Never fetched" },
    ]);
    expect(updates).toHaveLength(1);
  });
});

describe("fetchSource", () => {
  it("fetches directly when CORS allows", async () => {
    const fetchImpl = vi.fn(async () => new Response(JSON.stringify(LEGACY), { status: 200 }));
    const fallback = vi.fn();
    const r = await fetchSource("https://example.com/legacy.json", fallback, { fetchImpl });
    expect(r.via).toBe("direct");
    expect(r.source.apps[0].name).toBe("Old App");
    expect(fallback).not.toHaveBeenCalled();
    expect(toSourceRecord(r)).toMatchObject({ url: "https://example.com/legacy.json", name: "Legacy", cache: LEGACY });
  });

  it("falls back on a network/CORS failure", async () => {
    const fetchImpl = vi.fn(async () => {
      throw new TypeError("Load failed");
    });
    const fallback = vi.fn(async () => new TextEncoder().encode(JSON.stringify(SIDESTORE)));
    const r = await fetchSource("https://github.example/apps.json", fallback, { fetchImpl });
    expect(r.via).toBe("fallback");
    expect(fallback).toHaveBeenCalledWith("https://github.example/apps.json");
    expect(r.source.apps[0].bundleIdentifier).toBe("com.SideStore.SideStore");
  });

  it("does not fall back on an HTTP error", async () => {
    const fetchImpl = vi.fn(async () => new Response("nope", { status: 404 }));
    const fallback = vi.fn();
    await expect(fetchSource("https://example.com/x.json", fallback, { fetchImpl })).rejects.toMatchObject({
      code: "http",
      status: 404,
    });
    expect(fallback).not.toHaveBeenCalled();
  });

  it("reports network failure without a fallback, bad JSON and bad URLs", async () => {
    const failing = vi.fn(async () => {
      throw new TypeError("Load failed");
    });
    await expect(fetchSource("https://example.com/x.json", undefined, { fetchImpl: failing })).rejects.toMatchObject({
      code: "network",
    });
    const notJson = vi.fn(async () => new Response("<html>", { status: 200 }));
    await expect(fetchSource("https://example.com/x.json", undefined, { fetchImpl: notJson })).rejects.toMatchObject({
      code: "not_json",
    });
    await expect(fetchSource("http://example.com/x.json")).rejects.toMatchObject({ code: "bad_url" });
    await expect(fetchSource("not a url")).rejects.toMatchObject({ code: "bad_url" });
  });
});
