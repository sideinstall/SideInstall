#!/bin/sh
# Builds third_party/tailscale-web (our build of tailscale-web, MIT) to
# WebAssembly for the engine Worker: web/src/tailscale-pkg/main.wasm plus
# Go's wasm_exec.js. Needs Go (the version in its go.mod, or newer).
set -eu

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/web/src/tailscale-pkg"
mkdir -p "$out"
cd "$root/third_party/tailscale-web"

# -trimpath keeps local paths out of the published file. -buildvcs=false keeps
# the commit out, so the file (and its hashed name on the site) only changes
# when the code does.
GOOS=js GOARCH=wasm go build -trimpath -buildvcs=false -ldflags='-s -w' -o "$out/main.wasm" .
goroot="$(go env GOROOT)"
if [ -f "$goroot/lib/wasm/wasm_exec.js" ]; then
  cp "$goroot/lib/wasm/wasm_exec.js" "$out/wasm_exec.js"
else
  cp "$goroot/misc/wasm/wasm_exec.js" "$out/wasm_exec.js"
fi
echo "tailscale-web built: web/src/tailscale-pkg ($(du -h "$out/main.wasm" | cut -f1 | tr -d ' '))"
