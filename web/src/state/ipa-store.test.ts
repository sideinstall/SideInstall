import { afterEach, describe, expect, it } from "vitest";
import { memoryKv } from "./idb";
import { clearIpas, keepIpa, keptIpa, keptIpaTotal, pruneIpas, useIpaStore } from "./ipa-store";
import { sanitizeApp } from "./store";

afterEach(() => useIpaStore(null));

describe("kept IPAs", () => {
  it("are kept, counted, pruned to the records that point at them, and cleared", async () => {
    useIpaStore(memoryKv());
    expect(await keepIpa("a", new Blob([new Uint8Array(3)]), "A.ipa")).toBe(true);
    expect(await keepIpa("b", new Blob([new Uint8Array(5)]), "B.ipa")).toBe(true);
    const a = await keptIpa("a");
    expect(a?.name).toBe("A.ipa");
    expect(new Uint8Array(await a!.file.arrayBuffer())).toHaveLength(3);
    expect(await keptIpaTotal()).toEqual({ count: 2, bytes: 8 });
    await pruneIpas(new Set(["b"]));
    expect(await keptIpa("a")).toBeUndefined();
    expect(await keptIpaTotal()).toEqual({ count: 1, bytes: 5 });
    await clearIpas();
    expect(await keptIpaTotal()).toEqual({ count: 0, bytes: 0 });
  });

  it("fall back to nothing without IndexedDB", async () => {
    expect(await keepIpa("a", new Blob([]), "A.ipa")).toBe(false);
    expect(await keptIpa("a")).toBeUndefined();
  });

  it("stay on app records that point at them", () => {
    const base = { bundleId: "com.a", origin: { kind: "file", fileName: "A.ipa" } };
    expect(sanitizeApp({ ...base, keptIpa: { id: "k", size: 9 } }, [])?.keptIpa).toEqual({ id: "k", size: 9 });
    expect(sanitizeApp({ ...base, keptIpa: { size: 9 } }, [])?.keptIpa).toBeUndefined();
  });
});
