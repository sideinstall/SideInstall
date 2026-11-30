# tailscale-web (Sideinstall Web's build)

Go source of [tailscale-web](https://github.com/adrianosela/tailscale-web)
(MIT, see [LICENSE](LICENSE)) at commit `b333601`, compiled to WebAssembly by
`scripts/build-tailscale.sh` for Sideinstall Web's engine Worker. The page
loads it with `web/src/worker/tsweb.ts` instead of the npm package.

Changes from upstream:

- Built against upstream `tailscale.com` v1.102.3: the local `replace` of the
  author's tailscale fork and the `feature/webrtc` import it needs are gone,
  and so is the WebRTC signaling debug setting. Browsers only use DERP.
- `conn.go`: `write()` returns a Promise and writes happen in call order;
  `onClose(fn)` reports how a connection ended (null, or the error, e.g. a
  reset); data that arrives before `onData` is registered is kept, not
  dropped; reads take up to 64 KiB (a whole UDP datagram).
- New calls (`main.go`, `internal/network/probe.go`): `dialUDP`, `peers()`
  (structured, instead of `tailscale status` text), `icmpEcho(ip, ttl, …)`
  and `udpProbe(ip, port, ttl, …)` through the netstack's gVisor stack (read
  from netstack.Impl's unexported `ipstack` field by reflection), for ping
  and traceroute with IPv4 and IPv6.
