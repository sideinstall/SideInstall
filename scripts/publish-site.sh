#!/bin/sh
# Builds the site and copies it into a local clone of
# sideinstall/sideinstall.github.io (https://sideinstall.github.io).
# Commit and push in that clone yourself; GitHub Actions takes this over later.
#
#   sh scripts/publish-site.sh [path to the sideinstall.github.io clone]
#
# Default path: ../sideinstall.github.io next to this repository.
set -eu

root="$(cd "$(dirname "$0")/.." && pwd)"
site="${1:-$root/../sideinstall.github.io}"

if [ ! -d "$site/.git" ]; then
  echo "not a git clone: $site" >&2
  exit 1
fi
site="$(cd "$site" && pwd)"
if [ "$site" = "$root" ]; then
  echo "refusing to publish into the source repository" >&2
  exit 1
fi

cd "$root"
npm run build
sh scripts/build-pair-helper.sh

# Replace the previous build; keep the clone's own files.
# pair-helper.sh and pair-helper.swift (the shell and Swift mDNS relays) live
# only in that repo; the Rust one is built here (tools/pair-helper).
find "$site" -mindepth 1 -maxdepth 1 ! -name .git ! -name README.md ! -name CNAME \
  ! -name pair-helper.sh ! -name pair-helper.swift -exec rm -rf {} +
cp -R web/dist/. "$site/"
# The Rust pairing helper: binaries under helper/, the installer as helper.sh,
# and the Windows one as helper.exe (short enough to type on the PC).
mkdir -p "$site/helper"
for f in target/pair-helper-dist/pair-helper-*; do
  case "$f" in
    *.exe) cp "$f" "$site/helper.exe" ;;
    *) cp "$f" "$site/helper/" ;;
  esac
done
cp tools/pair-helper/install.sh "$site/helper.sh"
# Serve files as they are (no Jekyll).
touch "$site/.nojekyll"
commit="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
printf 'Built from sideinstall/SideInstall %s on %s\n' "$commit" "$(date -u +%Y-%m-%dT%H:%MZ)" > "$site/build.txt"

echo "copied web/dist into $site (SideInstall $commit). Commit and push there."
