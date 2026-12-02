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
# The site's address only goes into the pairing relay's copies here, so its
# QR code opens this site: $SITE_URL, else https://<the clone's CNAME>/, else
# https://<the clone's folder name>/ for a *.github.io repository.
#
# The pairing relay's installer (relay.sh) and the Swift relay
# (wisp-relay.swift) come from a clone of sideinstall/WISPProxy: $WISPPROXY,
# default ../WISPProxy. Its binaries are that repository's release assets,
# not part of the site.
set -eu

root="$(cd "$(dirname "$0")/.." && pwd)"
site="${1:-$root/../sideinstall.github.io}"
relay="${WISPPROXY:-$root/../WISPProxy}"
if [ ! -f "$relay/install.sh" ] || [ ! -f "$relay/swift/wisp-relay.swift" ]; then
  echo "no WISPProxy clone with install.sh and swift/wisp-relay.swift at $relay (set WISPPROXY)" >&2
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
# The pairing relay's short URLs, pointed at this site: the installer (it
# downloads WISPProxy's lite build from its latest release and runs it with
# --pairing) and the Swift relay. Their "# published-site" /
# "// published-site" lines get the address.
sed "s|^site=\"\${SIW_SITE:-[^}]*}\" # published-site\$|site=\"\${SIW_SITE:-$url}\" # published-site|" \
  "$relay/install.sh" > "$site/relay.sh"
sed "s|return \"[^\"]*\" // published-site\$|return \"$url\" // published-site|" \
  "$relay/swift/wisp-relay.swift" > "$site/wisp-relay.swift"
grep -q "SIW_SITE:-$url}\" # published-site" "$site/relay.sh" || {
  echo "relay.sh: no published-site line to fill in" >&2
  exit 1
}
grep -q "return \"$url\" // published-site" "$site/wisp-relay.swift" || {
  echo "wisp-relay.swift: no published-site line to fill in" >&2
  exit 1
}
# The retired pairing helper's short URLs (older instructions, its README)
# get the relay that replaced it.
cp "$site/relay.sh" "$site/helper.sh"
cp "$site/wisp-relay.swift" "$site/pair-helper.swift"
# Serve files as they are (no Jekyll).
touch "$site/.nojekyll"
commit="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
relay_commit="$(git -C "$relay" rev-parse --short HEAD 2>/dev/null || echo unknown)"
printf 'Built from sideinstall/SideInstall %s on %s for %s (relay: sideinstall/WISPProxy %s)\n' \
  "$commit" "$(date -u +%Y-%m-%dT%H:%MZ)" "$url" "$relay_commit" > "$site/build.txt"

echo "copied web/dist into $site (SideInstall $commit) for $url. Commit and push there."
