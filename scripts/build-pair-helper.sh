#!/bin/sh
# Builds the pairing helper (tools/pair-helper) for the platforms the site
# offers, into target/pair-helper-dist/:
#   pair-helper-linux-x86_64    static (musl): Linux, WSL1
#   pair-helper-linux-aarch64   static (musl): Linux on ARM, Termux
#   pair-helper-macos           universal (Apple silicon and Intel), built on a Mac only
#   pair-helper-windows-x86_64.exe  Windows 10/11 (ARM ones run it emulated); needs
#                               mingw-w64 (brew install mingw-w64, apt install gcc-mingw-w64-x86-64)
# Linux builds link with rustup's rust-lld, so no cross toolchain is needed.
set -eu

if [ -d "$HOME/.cargo/bin" ]; then
  PATH="$HOME/.cargo/bin:$PATH"
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/target/pair-helper-dist"
mkdir -p "$out"
cd "$root"

host="$(rustc -vV | sed -n 's/^host: //p')"
lld_dir="$(rustc --print sysroot)/lib/rustlib/$host/bin"

# Keep local paths (home folder, checkout) out of the binaries, and strip them.
common="--remap-path-prefix=$HOME=/home --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup --remap-path-prefix=$root=/siw -C strip=symbols"

build() { # target, extra rustflags, linker (optional)
  target=$1
  rustup target add "$target" >/dev/null 2>&1 || true
  var=$(echo "$target" | tr 'a-z-' 'A-Z_')
  if [ -n "${3:-}" ]; then
    env PATH="$lld_dir:$PATH" "CARGO_TARGET_${var}_LINKER=$3" "CARGO_TARGET_${var}_RUSTFLAGS=$common $2" \
      cargo build --release -q -p siw-pair-helper --target "$target"
  else
    env "CARGO_TARGET_${var}_RUSTFLAGS=$common $2" cargo build --release -q -p siw-pair-helper --target "$target"
  fi
}

build x86_64-unknown-linux-musl "-C linker-flavor=ld.lld -C link-self-contained=yes" rust-lld
cp target/x86_64-unknown-linux-musl/release/pair-helper "$out/pair-helper-linux-x86_64"
build aarch64-unknown-linux-musl "-C linker-flavor=ld.lld -C link-self-contained=yes" rust-lld
cp target/aarch64-unknown-linux-musl/release/pair-helper "$out/pair-helper-linux-aarch64"

if command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
  build x86_64-pc-windows-gnu "-C target-feature=+crt-static" x86_64-w64-mingw32-gcc
  cp target/x86_64-pc-windows-gnu/release/pair-helper.exe "$out/pair-helper-windows-x86_64.exe"
else
  echo "no x86_64-w64-mingw32-gcc (mingw-w64): skipping the Windows build" >&2
fi

if [ "$(uname -s)" = Darwin ]; then
  build aarch64-apple-darwin ""
  build x86_64-apple-darwin ""
  lipo -create -output "$out/pair-helper-macos" \
    target/aarch64-apple-darwin/release/pair-helper target/x86_64-apple-darwin/release/pair-helper
else
  echo "not on a Mac: skipping pair-helper-macos" >&2
fi

ls -l "$out" | awk 'NR > 1 { printf "pair-helper built: %s (%d KB)\n", $NF, $5 / 1024 }'
