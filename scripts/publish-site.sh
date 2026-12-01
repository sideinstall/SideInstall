#!/bin/sh
# Builds the site and copies it into a local clone of the repository that
# serves it: sideinstall/sideinstall.github.io (https://sideinstall.github.io),
# or another one for another domain. Commit and push in that clone yourself;
# GitHub Actions takes this over later.
#
#   sh scripts/publish-site.sh [path to the site's clone]
#
# Default path: ../sideinstall.github.io next to this repository.
#
# Nothing in the app names its domain: the page works from its own address.
# The site's address only goes into the pairing helper's copies here, so its
# QR code opens this site: $SITE_URL, else https://<the clone's CNAME>/, else
# https://<the clone's folder name>/ for a *.github.io repository.
#
# The helper's installer (helper.sh) and Swift version come from a clone of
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

if [ -n "${SITE_URL:-}" ]; then
  url="$SITE_URL"
elif [ -s "$site/CNAME" ]; then
  url="https://$(head -n 1 "$site/CNAME" | tr -d ' \r')/"
else
  case "$(basename "$site")" in
    *.github.io) url="https://$(basename "$site")/" ;;
    *)
      echo "can't tell this site's address: set SITE_URL (https://…/)" >&2
      exit 1
      ;;
  esac
fi
case "$url" in
  https://*/) ;;
  https://*) url="$url/" ;;
  *)
    echo "SITE_URL must be https: $url" >&2
    exit 1
    ;;
esac

cd "$root"
npm run build

# Replace the previous build; keep the clone's own files.
find "$site" -mindepth 1 -maxdepth 1 ! -name .git ! -name README.md ! -name CNAME -exec rm -rf {} +
cp -R web/dist/. "$site/"
# The pairing helper's short URLs, pointed at this site: the installer (it
# downloads the binaries from PairingHelper's latest release) and the Swift
# version. Their "# published-site" / "// published-site" lines get the address.
sed "s|^site=\"\${SIW_SITE:-[^}]*}\" # published-site\$|site=\"\${SIW_SITE:-$url}\" # published-site|" \
  "$helper/install.sh" > "$site/helper.sh"
sed "s|return \"[^\"]*\" // published-site\$|return \"$url\" // published-site|" \
  "$helper/swift/pair-helper.swift" > "$site/pair-helper.swift"
grep -q "SIW_SITE:-$url}\" # published-site" "$site/helper.sh" || {
  echo "helper.sh: no published-site line to fill in" >&2
  exit 1
}
grep -q "return \"$url\" // published-site" "$site/pair-helper.swift" || {
  echo "pair-helper.swift: no published-site line to fill in" >&2
  exit 1
}
# Serve files as they are (no Jekyll).
touch "$site/.nojekyll"
commit="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
helper_commit="$(git -C "$helper" rev-parse --short HEAD 2>/dev/null || echo unknown)"
printf 'Built from sideinstall/SideInstall %s on %s for %s (pairing helper: sideinstall/PairingHelper %s)\n' \
  "$commit" "$(date -u +%Y-%m-%dT%H:%MZ)" "$url" "$helper_commit" > "$site/build.txt"

echo "copied web/dist into $site (SideInstall $commit) for $url. Commit and push there."
