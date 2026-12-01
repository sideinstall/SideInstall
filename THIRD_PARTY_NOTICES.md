# Third-party notices

Sideinstall Web is MIT licensed (see [LICENSE](LICENSE)). Its dependencies come
with their own licenses through Cargo and npm. This file covers code adapted
into this repository from other projects.

| Where | From | License | What |
|---|---|---|---|
| `crates/siw-engine/src/mdns.rs` | [barismd/BariStore](https://github.com/barismd/BariStore) `src/mdns.rs` | MIT | The pairable host's raw mDNS announcement: record layout (PTR, SRV, TXT, A in one response, cache-flush bits) and the name/record encoding |
| `tools/pair-helper/src/dns.rs` | BariStore `src/mdns.rs` (through `crates/siw-engine/src/mdns.rs`) | MIT | The same announcement layout, written by the pairing helper |
| `crates/siw-http` | BariStore `src/http.rs` | MIT | HTTP/1.1 client and WebSocket framing, adapted to rustls over caller-provided connections |
| `crates/siw-apple` | BariStore `src/apple/*`, `src/srp.rs` | MIT | GrandSlam sign-in, two-factor, anisette v3 client, developer services, SRP |
| `crates/siw-sign` | BariStore `src/sign/*`, `src/der.rs`, `src/icons.rs`, `src/apple/portal.rs` (key and CSR), `src/install.rs` (certificate chain, entitlements from the profile), Apple certificate assets | MIT | IPA reading and signing, CMS, PKCS#12, CSR, CgBI icons |
| `crates/siw-engine/src/flows.rs` | BariStore `src/install.rs` | MIT | App ID naming, reuse and app-group rules for installs and refreshes |
| `third_party/tailscale-web` | [adrianosela/tailscale-web](https://github.com/adrianosela/tailscale-web) at `b333601` | MIT (its own LICENSE file is kept there) | The Go program that runs a Tailscale node in the browser; our changes are listed in its README |
| `web/src/tailscale-pkg/wasm_exec.js` (copied at build time) | The Go distribution's `lib/wasm/wasm_exec.js` | BSD-3-Clause (the Go Authors) | Glue that runs Go's WebAssembly |
| `crates/siw-http/certs/AppleRootCA.cer`, `AppleRootCAG3.cer` | Apple's public root certificates (https://www.apple.com/certificateauthority/) | Apple's terms for its CA certificates | Trust roots for gsa.apple.com, which Mozilla's store doesn't include |

The TLS trust store also includes `webpki-roots` (Mozilla's CA list, data under CDLA-Permissive-2.0).

The pairing helper's binaries on the site (`helper/pair-helper-*`, built from
`tools/pair-helper`, and `helper.exe`) contain socket2, qrcodegen, ctrlc,
bitflags and cfg-if (MIT, or MIT / Apache-2.0); for the WebRTC link, RustCrypto's
p256, ecdsa, elliptic-curve, aes-gcm, sha1, sha2, hmac and the crates they use
(MIT / Apache-2.0), subtle (BSD-3-Clause), rand_core and getrandom
(MIT / Apache-2.0); libc and nix on Linux and
macOS, plus block2, dispatch2 and objc2 on macOS (MIT; dispatch2 also Zlib);
windows-sys on Windows (MIT / Apache-2.0). The Linux builds link musl libc
statically (MIT). The Windows build links MinGW-w64's startup code (ZPL 2.1
and other permissive licenses) and libgcc (GPL with the GCC Runtime Library
Exception) statically, and uses the system's Universal CRT.

Libraries used as dependencies, not copied, are credited in
[docs/code-architecture.md](docs/code-architecture.md) section 12. They include
jkcoxson/idevice (MIT), whose `PairableHost` runs the pairing, and tailscale.com (BSD-3-Clause) and gVisor (Apache-2.0), which the tailscale-web build compiles in.

## BariStore

```
MIT License

Copyright (c) 2026 BariStore contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
