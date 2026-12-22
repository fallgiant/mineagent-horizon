#!/usr/bin/env bash
# Set up a development checkout of MineAgent for Horizon.
#
#   scripts/setup.sh              # check prerequisites only (safe, changes nothing)
#   scripts/setup.sh --launcher   # also install the pinned horizon-launcher and Horizon nightly
#   scripts/setup.sh --mcp        # also build and install mineagent-horizon-mcp to ~/.local/bin
#   scripts/setup.sh --all        # both
#
# The offline work (core brain, MCP server, Python QA tooling) needs only Rust >= 1.85 and
# Python >= 3.10. Building the mod into a real game also needs the Horizon launcher and your own
# copy of Minecraft: Java Edition (Horizon prepares its resources from it).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../pins.env
source "$ROOT/pins.env"
BIN="$HOME/.local/bin"
SHARE="$HOME/.local/share/mineagent-horizon"
LAUNCHER=0 MCP=0
while (($#)); do
  case "$1" in
    --launcher) LAUNCHER=1 ;;
    --mcp) MCP=1 ;;
    --all) LAUNCHER=1 MCP=1 ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "Unknown option $1" >&2; exit 2 ;;
  esac
  shift
done

ok()   { printf '  \033[32mok\033[0m    %s\n' "$*"; }
warn() { printf '  \033[33mwarn\033[0m  %s\n' "$*"; }
bad()  { printf '  \033[31mmiss\033[0m  %s\n' "$*"; MISSING=1; }
MISSING=0
ver_ge() { [[ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -1)" == "$2" ]]; }

echo "Prerequisites"
command -v git >/dev/null && ok "git $(git --version | awk '{print $3}')" || bad "git"
if command -v cargo >/dev/null; then
  rv=$(rustc --version | awk '{print $2}')
  ver_ge "$rv" 1.85.0 && ok "rust $rv" || bad "rust $rv (need >= 1.85 for edition 2024; run: rustup update)"
else
  bad "rust/cargo (install from https://rustup.rs)"
fi
if command -v python3 >/dev/null; then
  pv=$(python3 -c 'import sys; print("%d.%d.%d" % sys.version_info[:3])')
  ver_ge "$pv" 3.10.0 && ok "python $pv" || bad "python $pv (need >= 3.10)"
else
  bad "python3"
fi
if command -v horizon-launcher >/dev/null; then
  hv=$(horizon-launcher --version 2>/dev/null | awk '{print $2}')
  [[ $hv == "$LAUNCHER_VERSION" ]] && ok "horizon-launcher $hv" \
    || warn "horizon-launcher $hv (pinned: $LAUNCHER_VERSION; scripts/setup.sh --launcher installs it)"
else
  warn "horizon-launcher not found (only needed to build/play the mod; scripts/setup.sh --launcher)"
fi
command -v systemd-run >/dev/null && ok "systemd-run (games get their own scope)" \
  || warn "systemd-run missing: games launched from an agent shell may die with that shell"
command -v java >/dev/null && ok "java (parity checks)" || warn "java not found (only for tools/parity, maintainer-only)"
command -v node >/dev/null && ok "node (parity checks)" || warn "node not found (only for tools/parity, maintainer-only)"
((MISSING)) && { echo; echo "Install the missing tools above, then re-run."; exit 1; }

if ((LAUNCHER)); then
  echo; echo "Horizon launcher $LAUNCHER_VERSION"
  mkdir -p "$BIN" "$SHARE/downloads"
  dest="$SHARE/launcher-$LAUNCHER_VERSION"
  if [[ -x $dest/horizon-launcher ]]; then
    ok "already in $dest"
  else
    tarball="$SHARE/downloads/horizon-launcher-linux-x86_64-$LAUNCHER_VERSION.tar.gz"
    curl -fL --retry 3 -o "$tarball.part" "$LAUNCHER_URL"
    mv "$tarball.part" "$tarball"
    echo "$LAUNCHER_SHA256  $tarball" | sha256sum -c --status || { echo "checksum mismatch for $tarball" >&2; exit 1; }
    mkdir -p "$dest"
    tar -xzf "$tarball" -C "$dest"
    exe=$(find "$dest" -type f -name horizon-launcher -perm -u+x | head -1)
    [[ -n $exe ]] || { echo "no horizon-launcher binary in the tarball" >&2; exit 1; }
    [[ $exe == "$dest/horizon-launcher" ]] || ln -sfn "$exe" "$dest/horizon-launcher"
    ok "installed to $dest"
  fi
  ln -sfn "$dest/horizon-launcher" "$BIN/horizon-launcher"
  HL="$BIN/horizon-launcher"
  echo "Horizon $HORIZON_VERSION"
  if "$HL" versions --installed --json | python3 -c "import json,sys; sys.exit(0 if sys.argv[1] in json.load(sys.stdin)['installed'] else 1)" "$HORIZON_VERSION"; then
    ok "already installed"
  else
    "$HL" install "$HORIZON_VERSION"
  fi
  echo "Preparing game resources from your Minecraft: Java Edition install"
  "$HL" prepare --version "$HORIZON_VERSION" || {
    echo "No local Minecraft found; sign in (horizon-launcher account sign-in) and download from Mojang:"
    "$HL" prepare --version "$HORIZON_VERSION" --download
  }
fi

if ((MCP)); then
  echo; echo "mineagent-horizon-mcp"
  "$ROOT/scripts/build-mcp.sh" --install
fi

echo; echo "Done. Next: make test   (offline)   |   scripts/dev.sh build   (needs the launcher)"
case ":$PATH:" in *":$BIN:"*) ;; *) echo "Note: add $BIN to your PATH.";; esac
