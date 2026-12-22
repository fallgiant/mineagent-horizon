#!/usr/bin/env bash
# Build this checkout's mod into a private dev instance and play it.
#
#   scripts/dev.sh build  [INSTANCE]           # native-build mod/mineagent; prints the version id
#   scripts/dev.sh play   [INSTANCE] [WORLD]   # start the last build (own systemd scope), wait for the socket
#   scripts/dev.sh stop   [INSTANCE]           # quit that game cleanly
#   scripts/dev.sh status                      # list running MineAgent games
#
# INSTANCE defaults to $MINEAGENT_DEV_INSTANCE or "mineagent-dev"; WORLD to "DevWorld" (created if
# missing). Use a different instance per developer/agent working on the same machine.
# Set MINEAGENT_CREATIVE=1 to create new worlds in creative mode.
# The game window opens on $WAYLAND_DISPLAY/$DISPLAY; point those at a headless desktop for agents.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../pins.env
source "$ROOT/pins.env"
HL=${HORIZON_LAUNCHER:-horizon-launcher}
RUN="${XDG_RUNTIME_DIR:-/tmp}/horizon-mineagent"
STATE="$HOME/.local/state/mineagent-horizon/dev"
cmd=${1:-help}; shift || true
inst=${1:-${MINEAGENT_DEV_INSTANCE:-mineagent-dev}}
command -v "$HL" >/dev/null || [[ $cmd == help || $cmd == status ]] || { echo "horizon-launcher not found: run scripts/setup.sh --launcher" >&2; exit 1; }
mkdir -p "$STATE"

inst_home() { "$HL" instance list --json | python3 -c "import json,sys; print(next((i['home'] for i in json.load(sys.stdin) if i['id']==sys.argv[1]),''))" "$1"; }

case "$cmd" in
  build)
    if [[ -z $(inst_home "$inst") ]]; then
      # The launcher derives the id from the name: "mineagent-dev" stays "mineagent-dev".
      "$HL" instance create "$inst" >/dev/null
      [[ -n $(inst_home "$inst") ]] || { echo "created an instance but its id is not $inst; use: $HL instance list" >&2; exit 1; }
      echo "Created instance $inst"
    fi
    echo "Building mod/mineagent for $inst (the first build downloads Horizon's SDK and Rust; ~1 GB)"
    out=$("$HL" native-build "$ROOT/mod/mineagent" --instance "$inst" --version "$HORIZON_VERSION" --trust-native-code 2>&1) || { echo "$out"; exit 1; }
    echo "$out" | tail -3
    ver=$(grep -oE 'native-[0-9a-f]{7}-[0-9a-f]+' <<<"$out" | tail -1)
    [[ -n $ver ]] || { echo "could not read the build's version id" >&2; exit 1; }
    echo "$ver" > "$STATE/$inst.version"
    home=$(inst_home "$inst"); mkdir -p "$home/config"
    [[ -f $home/config/mineagent.json ]] || echo '{"trustedUsernames":[],"trustedUuids":[],"trustedChatOnly":true,"directChatCommandsEnabled":true}' > "$home/config/mineagent.json"
    echo "Built $ver -> run: scripts/dev.sh play $inst"
    ;;
  play)
    world=${2:-DevWorld}
    ver=$(cat "$STATE/$inst.version" 2>/dev/null) || { echo "no build for $inst yet: scripts/dev.sh build $inst" >&2; exit 1; }
    mkdir -p "$RUN"
    args=(play --instance "$inst" --version "$ver" --world "$world" --arg --control-socket --arg "$RUN/$inst.control.sock")
    [[ ${MINEAGENT_CREATIVE:-0} == 1 ]] && args+=(--creative)
    launch=("$HL" "${args[@]}")
    # A game started inside an agent's shell scope dies when that scope is reaped: give it its own.
    if command -v systemd-run >/dev/null && systemctl --user is-system-running 2>/dev/null | grep -qE 'running|degraded'; then
      launch=(systemd-run --user --scope --collect --quiet "--unit=mineagent-$inst-$(date +%s)" -- "${launch[@]}")
    fi
    log="$STATE/$inst.log"
    setsid "${launch[@]}" </dev/null >"$log" 2>&1 &
    echo "Starting $inst on $ver (world $world); log: $log"
    for _ in $(seq 1 90); do
      if [[ -S $RUN/$inst.sock ]] && python3 - "$RUN/$inst.sock" <<'PY' 2>/dev/null; then
import json, socket, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(3); s.connect(sys.argv[1])
s.sendall(b'{"id":1,"tool":"game.get_state","arguments":{}}\n')
sys.exit(0 if json.loads(s.makefile().readline()).get("result", {}).get("inWorld") else 1)
PY
        echo "In world. MineAgent socket: $RUN/$inst.sock"; exit 0
      fi
      sleep 2
    done
    echo "Not in the world after 180 s; see $log" >&2; exit 1
    ;;
  stop)
    sock="$RUN/$inst.control.sock"
    [[ -S $sock ]] || { echo "$inst is not running"; exit 0; }
    ctl=$(command -v horizon-ctl || echo "$HOME/.local/share/horizon-launcher/versions/$HORIZON_VERSION/horizon-ctl")
    [[ -x $ctl ]] || { echo "horizon-ctl not found (it ships with the installed Horizon version)" >&2; exit 1; }
    "$ctl" --socket "$sock" --timeout 10 quit
    echo "Asked $inst to quit (the world is saved on quit)"
    ;;
  status)
    if command -v mineagent-horizon-mcp >/dev/null; then mineagent-horizon-mcp --list-instances
    else ls "$RUN"/*.sock 2>/dev/null || echo "no MineAgent games running"; fi
    ;;
  *) sed -n '2,13p' "$0" ;;
esac
