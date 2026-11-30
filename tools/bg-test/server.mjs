#!/usr/bin/env node
// Background-execution test for iOS Safari (spike S6). Not shipped.
//
// Question: while Safari is in the background (the user is in Settings),
// does a page keep running and keep its WebSocket open, with and without an
// <audio> element playing?
//
// Serves index.html and two looping WAVs (silence, a quiet tone), sends each
// test page a WebSocket ping every second, and appends every pong, beacon
// and final result to a JSON-lines file.
//
//   node tools/bg-test/server.mjs [--port 8790] [--out FILE]
//
// Listens on every address so a phone on the same Wi-Fi can open it. It
// serves only these files and stores only what the test page sends.

import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { WebSocketServer } from "ws";

const here = path.dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const option = (name, fallback) => {
  const i = args.indexOf(name);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};
const port = Number(option("--port", "8790"));
const out = path.resolve(option("--out", path.join(here, "results.jsonl")));

function log(entry) {
  const line = JSON.stringify({ at: Date.now(), ...entry });
  fs.appendFileSync(out, line + "\n");
  console.log(line.length > 240 ? `${line.slice(0, 240)}…` : line);
}

/** 16-bit mono PCM. A whole number of cycles, so the loop has no click. */
function wav(seconds, amplitude, hz) {
  const rate = 22050;
  const n = rate * seconds;
  const b = Buffer.alloc(44 + n * 2);
  b.write("RIFF", 0);
  b.writeUInt32LE(36 + n * 2, 4);
  b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20); // PCM
  b.writeUInt16LE(1, 22); // mono
  b.writeUInt32LE(rate, 24);
  b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32);
  b.writeUInt16LE(16, 34);
  b.write("data", 36);
  b.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) {
    const v = Math.round(Math.sin((2 * Math.PI * hz * i) / rate) * amplitude * 32767);
    b.writeInt16LE(v === 0 ? 0 : v, 44 + i * 2);
  }
  return b;
}

const audio = {
  "/silence.wav": wav(2, 0, 440),
  "/tone.wav": wav(2, 0.03, 440),
};

/** Safari loads media with Range requests and refuses a server that ignores them. */
function sendAudio(req, res, body) {
  const range = /^bytes=(\d*)-(\d*)$/.exec(req.headers.range ?? "");
  // Cacheable, so a loop replays from cache instead of fetching again.
  const headers = { "Content-Type": "audio/wav", "Accept-Ranges": "bytes", "Cache-Control": "public, max-age=3600" };
  if (!range) {
    res.writeHead(200, { ...headers, "Content-Length": body.length });
    res.end(req.method === "HEAD" ? undefined : body);
    return;
  }
  let start = range[1] === "" ? body.length - Number(range[2]) : Number(range[1]);
  let end = range[1] !== "" && range[2] !== "" ? Number(range[2]) : body.length - 1;
  start = Math.max(0, start);
  end = Math.min(body.length - 1, end);
  if (start > end) {
    res.writeHead(416, { ...headers, "Content-Range": `bytes */${body.length}` });
    res.end();
    return;
  }
  res.writeHead(206, { ...headers, "Content-Length": end - start + 1, "Content-Range": `bytes ${start}-${end}/${body.length}` });
  res.end(req.method === "HEAD" ? undefined : body.subarray(start, end + 1));
}

function readJson(req, limit = 4 * 1024 * 1024) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size > limit) {
        reject(new Error("too large"));
        req.destroy();
      } else chunks.push(c);
    });
    req.on("end", () => {
      try {
        resolve(JSON.parse(Buffer.concat(chunks).toString("utf8") || "null"));
      } catch (e) {
        reject(e);
      }
    });
    req.on("error", reject);
  });
}

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url ?? "/", "http://x");
  const from = req.socket.remoteAddress;
  if ((req.method === "GET" || req.method === "HEAD") && url.pathname === "/") {
    res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store" });
    res.end(req.method === "HEAD" ? undefined : fs.readFileSync(path.join(here, "index.html")));
    return;
  }
  if ((req.method === "GET" || req.method === "HEAD") && audio[url.pathname]) {
    sendAudio(req, res, audio[url.pathname]);
    return;
  }
  if (req.method === "POST" && (url.pathname === "/beacon" || url.pathname === "/result" || url.pathname === "/event")) {
    try {
      const body = await readJson(req);
      const { kind: event, ...rest } = body && typeof body === "object" ? body : { body };
      log({ kind: url.pathname.slice(1), event, from, ...rest });
      res.writeHead(204, { "Cache-Control": "no-store" });
      res.end();
    } catch {
      res.writeHead(400);
      res.end();
    }
    return;
  }
  res.writeHead(404, { "Content-Type": "text/plain" });
  res.end("not found");
});

const wss = new WebSocketServer({ server, path: "/ws" });
wss.on("connection", (ws, req) => {
  const from = req.socket.remoteAddress;
  let trial = "?";
  let seq = 0;
  const timer = setInterval(() => {
    if (ws.readyState === ws.OPEN) ws.send(JSON.stringify({ type: "ping", seq: ++seq, t: Date.now() }));
  }, 1000);
  ws.on("message", (data) => {
    let m;
    try {
      m = JSON.parse(String(data));
    } catch {
      return;
    }
    if (m.type === "hello") {
      trial = String(m.trial ?? "?");
      log({ kind: "ws-open", trial, from, mode: m.mode, ua: m.ua });
    } else if (m.type === "pong") {
      log({ kind: "ws-pong", trial, seq: m.seq, clientT: m.clientT, visibility: m.visibility });
    }
  });
  ws.on("close", (code, reason) => {
    clearInterval(timer);
    log({ kind: "ws-close", trial, code, reason: String(reason), pingsSent: seq });
  });
  ws.on("error", (e) => log({ kind: "ws-error", trial, message: e.message }));
});

server.listen(port, "0.0.0.0", () => {
  console.log(`bg-test: http://0.0.0.0:${port}/  results → ${out}`);
});
