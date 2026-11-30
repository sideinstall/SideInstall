#!/usr/bin/env node
// Test fixture: a TCP port that takes connections and never answers, like the
// iPhone's other listeners do when remotepairingd has moved off a port.
// Used to check that each S1 step gives up on time instead of hanging.

import net from "node:net";

const port = Number(process.argv[2] ?? 50001);
const server = net.createServer((sock) => {
  console.log(`held connection from ${sock.remoteAddress}:${sock.remotePort}`);
  sock.on("error", () => {});
});
server.listen(port, "127.0.0.1", () => console.log(`silent server on 127.0.0.1:${port}`));
