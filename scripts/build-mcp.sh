#!/usr/bin/env bash
# Build the mineagent-horizon MCP server (stdio). --install copies it to ~/.local/bin.
#   scripts/build-mcp.sh [--install] [--register]   # --register also runs `claude mcp add`
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL=0 REGISTER=0
for a in "$@"; do
  case "$a" in
    --install) INSTALL=1 ;;
    --register) INSTALL=1 REGISTER=1 ;;
    -h|--help) sed -n '2,3p' "$0"; exit 0 ;;
    *) echo "Unknown option $a" >&2; exit 2 ;;
  esac
done
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
cargo build --release --manifest-path "$ROOT/mcp/Cargo.toml"
exe="$CARGO_TARGET_DIR/release/mineagent-horizon-mcp"
echo "Built $exe"
if ((INSTALL)); then
  mkdir -p "$HOME/.local/bin"
  install -m755 "$exe" "$HOME/.local/bin/mineagent-horizon-mcp"
  echo "Installed ~/.local/bin/mineagent-horizon-mcp"
fi
if ((REGISTER)); then
  command -v claude >/dev/null || { echo "claude CLI not found; register the server with your agent manually" >&2; exit 1; }
  claude mcp add -s user mineagent-horizon -- "$HOME/.local/bin/mineagent-horizon-mcp"
fi
