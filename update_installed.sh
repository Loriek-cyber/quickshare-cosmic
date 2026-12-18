#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$REPO_ROOT/app/main"
TAURI_DIR="$APP_DIR/src-tauri"
BIN_SRC="$TAURI_DIR/target/release/rquickshare"

NO_RESTART=false
for arg in "$@"; do
  case "$arg" in
    --no-restart) NO_RESTART=true ;;
    -h|--help)
      echo "Usage: $0 [--no-restart]"
      echo "Builds the frontend + Rust release binary and updates the installed rquickshare with sudo."
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

INSTALL_PATH="${INSTALL_PATH:-$(command -v rquickshare || echo /usr/local/bin/rquickshare)}"

echo "==> [1/3] Building frontend (Vite)..."
(cd "$APP_DIR" && npm run vite:build)

echo "==> [2/3] Building Rust release binary..."
cargo build --release --manifest-path "$TAURI_DIR/Cargo.toml"

if [[ ! -f "$BIN_SRC" ]]; then
  echo "Error: release binary not found at $BIN_SRC" >&2
  exit 1
fi

WAS_RUNNING=false
if pgrep -x rquickshare >/dev/null 2>&1; then
  WAS_RUNNING=true
fi

echo "==> [3/3] Installing to $INSTALL_PATH (requires sudo)..."
sudo install -Dm755 "$BIN_SRC" "$INSTALL_PATH"

echo "Updated $INSTALL_PATH successfully."

if [[ "$WAS_RUNNING" == "true" && "$NO_RESTART" == "false" ]]; then
  echo "==> Restarting rquickshare..."
  pkill -x rquickshare || true
  sleep 0.5
  nohup "$INSTALL_PATH" >/dev/null 2>&1 &
  disown || true
  echo "rquickshare restarted."
fi
