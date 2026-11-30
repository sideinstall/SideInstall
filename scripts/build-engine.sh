#!/bin/sh
# Builds crates/siw-engine to WASM and generates JS bindings into web/src/engine-pkg.
# Prefers the rustup toolchain in ~/.cargo/bin (a Homebrew rustc can shadow it).
set -eu

if [ -d "$HOME/.cargo/bin" ]; then
  PATH="$HOME/.cargo/bin:$PATH"
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
profile="${PROFILE:-release}"

cd "$root"
if [ "$profile" = "release" ]; then
  cargo build -p siw-engine --target wasm32-unknown-unknown --release
else
  cargo build -p siw-engine --target wasm32-unknown-unknown
fi

wasm-bindgen --target web --out-dir web/src/engine-pkg \
  "target/wasm32-unknown-unknown/$profile/siw_engine.wasm"
echo "engine built: web/src/engine-pkg ($profile)"
