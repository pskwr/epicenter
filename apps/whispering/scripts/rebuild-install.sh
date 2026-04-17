#!/usr/bin/env bash
# Rebuild whispering, reinstall the deb, and relaunch with stdout/stderr captured.
#
# Usage:
#   scripts/rebuild-install.sh            # full: build + install + launch
#   scripts/rebuild-install.sh --no-build # skip build, just reinstall current deb + launch
#   scripts/rebuild-install.sh --no-run   # build + install, don't launch
#
# Log of the running app lands in /tmp/whispering-run.log (tail -f to follow).

set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DEB_PATH="$APP_DIR/src-tauri/target/release/bundle/deb/Whispering_7.11.0_amd64.deb"
RUN_LOG="/tmp/whispering-run.log"
BUILD_LOG="/tmp/whispering-tauri-build.log"

SKIP_BUILD=0
SKIP_RUN=0
for arg in "$@"; do
	case "$arg" in
		--no-build) SKIP_BUILD=1 ;;
		--no-run)   SKIP_RUN=1 ;;
		*) echo "unknown arg: $arg" >&2; exit 2 ;;
	esac
done

echo "==> killing any running whispering instance"
pkill -f '^/usr/bin/whispering' 2>/dev/null || true
pkill -x whispering 2>/dev/null || true
sleep 0.5

if [[ "$SKIP_BUILD" -eq 0 ]]; then
	echo "==> building (tee -> $BUILD_LOG)"
	cd "$APP_DIR"
	# tauri-cli exits nonzero when the updater signing key is missing even
	# though the bundles build successfully — don't fail the whole script for
	# that, we verify by checking the .deb exists afterwards.
	bun x tauri build 2>&1 | tee "$BUILD_LOG" || true
fi

if [[ ! -f "$DEB_PATH" ]]; then
	echo "deb not found at $DEB_PATH" >&2
	exit 1
fi

echo "==> installing $DEB_PATH (sudo)"
sudo dpkg -i "$DEB_PATH"

if [[ "$SKIP_RUN" -eq 1 ]]; then
	echo "==> skipping launch (--no-run)"
	exit 0
fi

echo "==> launching whispering under XWayland (log -> $RUN_LOG)"
# GDK_BACKEND=x11 forces GTK through XWayland so the floating recording
# indicator respects alwaysOnTop / visible toggles (native Wayland ignores
# these — see tauri-apps/tao#1134 and tauri-apps/tauri#6162).
: > "$RUN_LOG"
GDK_BACKEND=x11 nohup whispering >"$RUN_LOG" 2>&1 &
disown || true

echo "==> started (pid $!). follow logs with:"
echo "    tail -f $RUN_LOG"
