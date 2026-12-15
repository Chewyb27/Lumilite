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
set -euo pipefail

REPO="Chewyb27/Lumilite"
BIN_PATH="/usr/local/bin/lumilite"
ROOT="/usr/local/lib/lumilite"          # LUMINITE_ROOT in the unit: the UI files live in $ROOT/static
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
want_static=$(jq -r '.body' <<<"$meta" | grep -oiE 'sha256-static[: ]+[0-9a-f]{64}' | grep -oE '[0-9a-f]{64}' | head -1 || true)
url=$(jq -r '[.assets[] | select(.name == "lumilite") | .browser_download_url] | first' <<<"$meta")
static_url=$(jq -r '[.assets[] | select(.name == "lumilite-static.tar.gz") | .browser_download_url] | first' <<<"$meta")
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

# the UI files: fetched and checked now, swapped in with the binary below
have_static=$(cat "$ROOT/static.sha256" 2>/dev/null || true)
new_static=""
if [ -n "${want_static:-}" ] && [ -n "$static_url" ] && [ "$static_url" != "null" ] && [ "$have_static" != "$want_static" ]; then
  curl -fsSL -o "$tmp/static.tar.gz" "$static_url"
  got=$(sha256sum "$tmp/static.tar.gz" | cut -d' ' -f1)
  if [ "$got" != "$want_static" ]; then
    echo "UI files sha256 mismatch: want $want_static got $got -- keeping current" >&2
    exit 1
  fi
  mkdir -p "$tmp/ui" && tar -xzf "$tmp/static.tar.gz" -C "$tmp/ui"
  [ -f "$tmp/ui/static/index.html" ] || { echo "UI archive has no static/index.html -- keeping current" >&2; exit 1; }
  new_static=1
fi

# only swap if something actually differs from what's installed
if [ -x "$BIN_PATH" ] && [ "$(sha256sum "$BIN_PATH" | cut -d' ' -f1)" = "$want_sha" ] && [ -z "$new_static" ]; then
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

if [ -n "$new_static" ]; then
  mkdir -p "$ROOT"
  rm -rf "$ROOT/static.new" && mv "$tmp/ui/static" "$ROOT/static.new"
  chmod -R a+rX "$ROOT/static.new"
  rm -rf "$ROOT/static.old"; [ -d "$ROOT/static" ] && mv "$ROOT/static" "$ROOT/static.old"
  mv "$ROOT/static.new" "$ROOT/static" && rm -rf "$ROOT/static.old"
  echo "$want_static" > "$ROOT/static.sha256"
  echo "installed UI files -> $ROOT/static"
fi
install -m 755 "$tmp/lumilite" "$BIN_PATH"
echo "installed $tag -> $BIN_PATH"
systemctl restart "$SERVICE"
echo "service restarted: $(systemctl is-active "$SERVICE")"