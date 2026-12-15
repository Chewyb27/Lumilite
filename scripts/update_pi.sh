#!/usr/bin/env bash
# Lumilite Pi updater: fetch the newest pi-<n> release from GitHub, verify its sha256,
# swap the binary in, restart the service. No Rust toolchain on the Pi -- just curl+jq+sha256sum.
#
# Usage:  update_pi.sh            (install/update, restart lumilite.service)
#         update_pi.sh --check    (print newest release + sha256, change nothing)
#
# Install once on the Pi:
#   sudo install -m 755 update_pi.sh /usr/local/bin/lumilite-update
#   sudo install -m 644 lumilite.service /etc/systemd/system/lumilite.service
#   sudo systemctl daemon-reload && sudo systemctl enable --now lumilite
# For the app's own update button (Settings -> About): lumilite-update.service, and the sudo rule in its header.
set -euo pipefail

REPO="Chewyb27/Lumilite"
BIN_PATH="/usr/local/bin/lumilite"
ROOT="/usr/local/lib/lumilite"          # LUMINITE_ROOT in the unit: $ROOT/static (UI files), $ROOT/assets (preset avatars, voices)
STATE_DIR="/var/lib/lumilite"
SERVICE="lumilite.service"
API="https://api.github.com/repos/$REPO/releases"

need() { command -v "$1" >/dev/null 2>&1 || { echo "missing dependency: $1" >&2; exit 1; }; }
need curl; need jq; need sha256sum

# newest pi-* release (tag pi-<n>, n increases; sort by published date, not lexicographically)
meta=$(curl -fsSL -H "Accept: application/vnd.github+json" "$API?per_page=100" \
  | jq -s '[.[][ ] | select(.tag_name | test("^pi-"))] | sort_by(.published_at) | last')
[ "$meta" = "null" ] && { echo "no pi-* release found in $REPO" >&2; exit 1; }

tag=$(jq -r '.tag_name' <<<"$meta")
want_sha=$(jq -r '.body' <<<"$meta" | grep -oiE 'sha256[: ]+[0-9a-f]{64}' | grep -oE '[0-9a-f]{64}' | head -1)
url=$(jq -r '[.assets[] | select(.name == "lumilite") | .browser_download_url] | first' <<<"$meta")
[ -z "$url" ] || [ "$url" = "null" ] && { echo "no 'lumilite' asset on $tag" >&2; exit 1; }

echo "newest: $tag"
[ -z "${want_sha:-}" ] && { echo "release notes carry no sha256 -- refusing to install" >&2; exit 1; }

if [ "${1:-}" = "--check" ]; then
  echo "sha256: $want_sha"
  exit 0
fi

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/lumilite" "$url"
chmod +x "$tmp/lumilite"
got_sha=$(sha256sum "$tmp/lumilite" | cut -d' ' -f1)
if [ "$got_sha" != "$want_sha" ]; then
  echo "sha256 mismatch: want $want_sha got $got_sha -- keeping current binary" >&2
  exit 1
fi

# folders shipped beside the binary (archive lumilite-<dir>.tar.gz, its sha256 as "sha256-<dir>:" in the notes):
# fetched and checked now, swapped in with the binary below. Only when changed: the archives are reproducible.
new_dirs=""
fetch_dir() {   # fetch_dir <dir> <a file every good archive has>
  local d="$1" must="$2" want have dl got
  want=$(jq -r '.body' <<<"$meta" | grep -oiE "sha256-$d[: ]+[0-9a-f]{64}" | grep -oE '[0-9a-f]{64}' | head -1 || true)
  dl=$(jq -r --arg n "lumilite-$d.tar.gz" '[.assets[] | select(.name == $n) | .browser_download_url] | first' <<<"$meta")
  have=$(cat "$ROOT/$d.sha256" 2>/dev/null || true)
  [ -n "$want" ] && [ -n "$dl" ] && [ "$dl" != "null" ] && [ "$have" != "$want" ] || return 0
  curl -fsSL -o "$tmp/$d.tar.gz" "$dl"
  got=$(sha256sum "$tmp/$d.tar.gz" | cut -d' ' -f1)
  [ "$got" = "$want" ] || { echo "$d sha256 mismatch: want $want got $got -- keeping current" >&2; exit 1; }
  mkdir -p "$tmp/x-$d" && tar -xzf "$tmp/$d.tar.gz" -C "$tmp/x-$d"
  [ -e "$tmp/x-$d/$d/$must" ] || { echo "$d archive has no $d/$must -- keeping current" >&2; exit 1; }
  echo "$want" > "$tmp/x-$d/sha256"
  new_dirs="$new_dirs $d"
}
fetch_dir static index.html
fetch_dir assets avatars

# only swap if something actually differs from what's installed
if [ -x "$BIN_PATH" ] && [ "$(sha256sum "$BIN_PATH" | cut -d' ' -f1)" = "$want_sha" ] && [ -z "$new_dirs" ]; then
  echo "already up to date ($tag)"
  exit 0
fi

# smoke-test before swapping: does it even start? (10s, expect it to print/listen then be killed)
mkdir -p "$STATE_DIR"
# timeout's 124 means it was still running after 10s -- the healthy case. Anything else is a crash.
# LUMINITE_HOME is what the binary reads for its data folder (--data-dir is not parsed).
rc=0
LUMINITE_HOME="$tmp/test-data" HOME="$tmp/test-data" timeout 10s "$tmp/lumilite" --serve >/dev/null 2>"$tmp/err" || rc=$?
if [ "$rc" -ne 124 ]; then
  echo "new binary exited early (code $rc) -- keeping current:" >&2
  tail -5 "$tmp/err" >&2 || true
  exit 1
fi

for d in $new_dirs; do
  mkdir -p "$ROOT"
  rm -rf "$ROOT/$d.new" && mv "$tmp/x-$d/$d" "$ROOT/$d.new"
  chmod -R a+rX "$ROOT/$d.new"
  rm -rf "$ROOT/$d.old"; [ -d "$ROOT/$d" ] && mv "$ROOT/$d" "$ROOT/$d.old"
  mv "$ROOT/$d.new" "$ROOT/$d" && rm -rf "$ROOT/$d.old"
  cp "$tmp/x-$d/sha256" "$ROOT/$d.sha256"
  echo "installed $d -> $ROOT/$d"
done
install -m 755 "$tmp/lumilite" "$BIN_PATH"
echo "installed $tag -> $BIN_PATH"
systemctl restart "$SERVICE"
echo "service restarted: $(systemctl is-active "$SERVICE")"