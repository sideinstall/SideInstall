import { describe, expect, it } from "vitest";
import {
  checkWebdavUrl,
  fileUrl,
  ipaEntries,
  linkTurnsStorageOn,
  parseMultistatus,
  RELAY_STORAGE_URL,
  safeName,
  sanitizeStorage,
  storageBase,
  storageHeaders,
  storedName,
} from "./ipa-storage";

// golang.org/x/net/webdav (wispproxy --store)
const goXml = `<?xml version="1.0" encoding="UTF-8"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>/</D:href><D:propstat><D:prop><D:resourcetype><D:collection xmlns:D="DAV:"/></D:resourcetype><D:displayname></D:displayname><D:getlastmodified>Sat, 05 Dec 2026 07:00:00 GMT</D:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response><D:response><D:href>/A%20B.ipa</D:href><D:propstat><D:prop><D:resourcetype></D:resourcetype><D:displayname>A B.ipa</D:displayname><D:getcontentlength>7</D:getcontentlength><D:getlastmodified>Sat, 05 Dec 2026 07:01:00 GMT</D:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>`;

// Apache mod_dav: live properties under another prefix.
const apacheXml = `<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:" xmlns:ns0="DAV:">
<D:response xmlns:lp1="DAV:" xmlns:lp2="http://apache.org/dav/props/">
<D:href>/dav/ipas/</D:href>
<D:propstat><D:prop><lp1:resourcetype><D:collection/></lp1:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
</D:response>
<D:response xmlns:lp1="DAV:" xmlns:lp2="http://apache.org/dav/props/">
<D:href>/dav/ipas/Tom%20%26%20Jerry.ipa</D:href>
<D:propstat><D:prop><lp1:resourcetype/><lp1:getcontentlength>123456</lp1:getcontentlength><lp1:getlastmodified>Fri, 04 Dec 2026 10:00:00 GMT</lp1:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
</D:response>
<D:response><D:href>/dav/ipas/notes.txt</D:href><D:propstat><D:prop><lp1:resourcetype xmlns:lp1="DAV:"/><lp1:getcontentlength xmlns:lp1="DAV:">3</lp1:getcontentlength></D:prop></D:propstat></D:response>
</D:multistatus>`;

// Nextcloud: d: prefix, full URLs in some servers' hrefs.
const nextcloudXml = `<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns"><d:response><d:href>https://cloud.example/remote.php/dav/files/me/IPAs/old%20app%20(2).ipa</d:href><d:propstat><d:prop><d:getcontentlength>42</d:getcontentlength><d:resourcetype/><oc:size>42</oc:size></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/me/IPAs/Sub/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response></d:multistatus>`;

// The Python and Swift relays.
const relayXml = `<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:"><D:response><D:href>/</D:href><D:propstat><D:prop><D:displayname></D:displayname><D:getlastmodified>Sat, 05 Dec 2026 07:00:00 GMT</D:getlastmodified><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response><D:response><D:href>/%E5%BD%B1%E7%89%87.ipa</D:href><D:propstat><D:prop><D:displayname>影片.ipa</D:displayname><D:getlastmodified>Sat, 05 Dec 2026 07:02:00 GMT</D:getlastmodified><D:resourcetype/><D:getcontentlength>99</D:getcontentlength><D:getcontenttype>application/octet-stream</D:getcontenttype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>`;

describe("parseMultistatus", () => {
  it("reads golang.org/x/net/webdav's answer", () => {
    expect(parseMultistatus(goXml)).toEqual([
      { name: "", folder: true, size: 0, modified: "Sat, 05 Dec 2026 07:00:00 GMT" },
      { name: "A B.ipa", folder: false, size: 7, modified: "Sat, 05 Dec 2026 07:01:00 GMT" },
    ]);
  });

  it("reads other prefixes, entities and full URLs", () => {
    const apache = parseMultistatus(apacheXml);
    expect(apache.map((e) => [e.name, e.folder, e.size])).toEqual([
      ["ipas", true, 0],
      ["Tom & Jerry.ipa", false, 123456],
      ["notes.txt", false, 3],
    ]);
    expect(ipaEntries(apache).map((e) => e.name)).toEqual(["Tom & Jerry.ipa"]);
    const nc = parseMultistatus(nextcloudXml);
    expect(nc.map((e) => [e.name, e.folder, e.size])).toEqual([
      ["old app (2).ipa", false, 42],
      ["Sub", true, 0],
    ]);
  });

  it("reads the relays' answer", () => {
    expect(ipaEntries(parseMultistatus(relayXml))).toEqual([
      { name: "影片.ipa", folder: false, size: 99, modified: "Sat, 05 Dec 2026 07:02:00 GMT" },
    ]);
    expect(parseMultistatus("not xml")).toEqual([]);
  });
});

describe("names", () => {
  it("keeps the picked name, and takes a file of the same size as it is", () => {
    const present = [
      { name: "App.ipa", folder: false, size: 10, modified: null },
      { name: "App (2).ipa", folder: false, size: 20, modified: null },
    ];
    expect(storedName("App.ipa", 10, present)).toEqual({ name: "App.ipa", reuse: true });
    expect(storedName("App.ipa", 20, present)).toEqual({ name: "App (2).ipa", reuse: true });
    expect(storedName("App.ipa", 30, present)).toEqual({ name: "App (3).ipa", reuse: false });
    expect(storedName("New.IPA", 30, present)).toEqual({ name: "New.IPA", reuse: false });
    expect(storedName("download", 30, present)).toEqual({ name: "download.ipa", reuse: false });
  });

  it("makes names the folder can take", () => {
    expect(safeName("../a/b\\c:d.ipa")).toBe("-a-b-c-d.ipa");
    expect(safeName(".hidden.ipa")).toBe("hidden.ipa");
    expect(safeName("  ")).toBe("app.ipa");
    expect(fileUrl(RELAY_STORAGE_URL, "A B#1.ipa")).toBe("http://storage.sideinstall.invalid/A%20B%231.ipa");
  });
});

describe("settings", () => {
  it("give the folder's URL and credentials", () => {
    expect(storageBase({ kind: "off" })).toBeNull();
    expect(storageBase(undefined)).toBeNull();
    expect(storageBase({ kind: "relay" })).toBe(RELAY_STORAGE_URL);
    expect(storageBase({ kind: "webdav", url: " https://nas.local:5006/ipas " })).toBe("https://nas.local:5006/ipas/");
    expect(storageBase({ kind: "webdav", url: "ftp://x/" })).toBeNull();
    expect(checkWebdavUrl("")).toBe("storage.url.empty");
    expect(checkWebdavUrl("https://u:p@nas/")).toBe("storage.url.bad");
    expect(checkWebdavUrl("http://192.0.2.5:8080/dav/")).toBeNull();
    expect(storageHeaders({ kind: "webdav", url: "http://x/", user: "me", password: "pä" })).toEqual([
      ["Authorization", `Basic ${btoa("me:pÃ¤")}`],
    ]);
    expect(storageHeaders({ kind: "relay" })).toEqual([]);
  });

  it("are read back, and turned on by a relay's link", () => {
    expect(sanitizeStorage({ kind: "relay", extra: 1 })).toEqual({ kind: "relay" });
    expect(sanitizeStorage({ kind: "webdav", url: "http://x/", user: "", password: 3 })).toEqual({ kind: "webdav", url: "http://x/" });
    expect(sanitizeStorage({ kind: "webdav" })).toEqual({ kind: "off" });
    expect(sanitizeStorage(null)).toEqual({ kind: "off" });
    expect(linkTurnsStorageOn("https://s/#/settings?relay=10.7.0.1%3A50891&rtc=a.b.c&store=relay")).toBe(true);
    expect(linkTurnsStorageOn("https://s/#/settings?relay=10.7.0.1:50891&rtc=a.b.c")).toBe(false);
  });
});
