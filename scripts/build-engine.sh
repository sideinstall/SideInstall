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

# Panic messages carry source paths. Map the local ones (home folder,
# checkout) to neutral prefixes so the published WASM doesn't show them.
# CARGO_ENCODED_RUSTFLAGS (0x1f-separated) survives spaces in paths; it
# replaces RUSTFLAGS, so pass extra flags through SIW_RUSTFLAGS.
# rustc applies the last matching rule, so the most specific comes last.
sep="$(printf '\037')"
flags="--remap-path-prefix=$HOME=/home"
flags="$flags$sep--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
flags="$flags$sep--remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup"
flags="$flags$sep--remap-path-prefix=$root=/siw"
for extra in ${SIW_RUSTFLAGS:-}; do
  flags="$flags$sep$extra"
done
CARGO_ENCODED_RUSTFLAGS="$flags"
export CARGO_ENCODED_RUSTFLAGS

if [ "$profile" = "release" ]; then
  cargo build -p siw-engine --target wasm32-unknown-unknown --release
else
  cargo build -p siw-engine --target wasm32-unknown-unknown
fi

wasm-bindgen --target web --out-dir web/src/engine-pkg \
  "target/wasm32-unknown-unknown/$profile/siw_engine.wasm"
echo "engine built: web/src/engine-pkg ($profile)"
