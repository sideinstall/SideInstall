#!/bin/sh
# Builds the site and copies it into a local clone of
# sideinstall/sideinstall.github.io (https://sideinstall.github.io).
# Commit and push in that clone yourself; GitHub Actions takes this over later.
#
#   sh scripts/publish-site.sh [path to the sideinstall.github.io clone]
#
# Default path: ../sideinstall.github.io next to this repository. The pairing
# helper's installer (helper.sh) and Swift version come from a clone of
# sideinstall/PairingHelper: $PAIRING_HELPER, default ../PairingHelper. Its
# binaries are that repository's release assets, not part of the site.
set -eu

root="$(cd "$(dirname "$0")/.." && pwd)"
site="${1:-$root/../sideinstall.github.io}"
helper="${PAIRING_HELPER:-$root/../PairingHelper}"
if [ ! -f "$helper/install.sh" ] || [ ! -f "$helper/swift/pair-helper.swift" ]; then
  echo "no PairingHelper clone at $helper (set PAIRING_HELPER)" >&2
  exit 1
fi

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

# Replace the previous build; keep the clone's own files.
find "$site" -mindepth 1 -maxdepth 1 ! -name .git ! -name README.md ! -name CNAME -exec rm -rf {} +
cp -R web/dist/. "$site/"
# The pairing helper's short URLs: the installer (it downloads the binaries
# from PairingHelper's latest release) and the Swift version.
cp "$helper/install.sh" "$site/helper.sh"
cp "$helper/swift/pair-helper.swift" "$site/pair-helper.swift"
# Serve files as they are (no Jekyll).
touch "$site/.nojekyll"
commit="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
helper_commit="$(git -C "$helper" rev-parse --short HEAD 2>/dev/null || echo unknown)"
printf 'Built from sideinstall/SideInstall %s on %s (pairing helper: sideinstall/PairingHelper %s)\n' \
  "$commit" "$(date -u +%Y-%m-%dT%H:%MZ)" "$helper_commit" > "$site/build.txt"

echo "copied web/dist into $site (SideInstall $commit). Commit and push there."
