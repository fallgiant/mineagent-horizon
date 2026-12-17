#!/usr/bin/env bash
# MineAgent for Horizon: install or update everything on this computer.
#
#   ./install.sh                 # first install (1 bot instance), or update an existing install
#   ./install.sh --bots 3        # make (or grow to) 3 bot instances
#   ./install.sh --trust Steve   # let player Steve command the bots from chat
#
# Re-running is safe: it skips what is done and rebuilds the mod from this package's source,
# so running a newer package's install.sh upgrades in place. See docs/01-install.md.
set -euo pipefail
umask 022

PKG="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=/dev/null
source "$PKG/VERSION.env"   # LAUNCHER_VERSION, LAUNCHER_SHA256, HORIZON_VERSION, HORIZON_COMMIT, PORT_COMMIT ...
PORT_DATE=${PORT_DATE:-0}

BOTS=""
TRUST=()
PIN=1
REGISTER_MCP=0
LAUNCHER_ONLY=0
STOP_RUNNING=0
ALLOW_DOWNGRADE=0
KEEP_OLD_BUILDS=0
usage() { sed -n '2,10p' "$0"; cat <<EOF

Options:
  --bots N            number of bot instances (default: keep current, at least 1)
  --trust NAME        trusted player who may command the bots in chat (repeatable)
  --stop-running      when updating, quit running bots first instead of stopping with an error
  --allow-downgrade   install even though this package is older than the installed one
  --keep-old-builds   keep the previous mod builds (about 1 GB each) instead of removing them
  --no-pin            don't change the launcher's auto-update settings
  --register-mcp      also register the MCP server with Claude Code (needs the claude CLI)
  --launcher-only     stop after installing the launcher and the pinned Horizon version
EOF
}
while (($#)); do
  case "$1" in
    --bots) BOTS=${2:?}; shift 2 ;;
    --trust) TRUST+=("${2:?}"); shift 2 ;;
    --stop-running) STOP_RUNNING=1; shift ;;
    --allow-downgrade) ALLOW_DOWNGRADE=1; shift ;;
    --keep-old-builds) KEEP_OLD_BUILDS=1; shift ;;
    --no-pin) PIN=0; shift ;;
    --register-mcp) REGISTER_MCP=1; shift ;;
    --launcher-only) LAUNCHER_ONLY=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option $1" >&2; usage; exit 2 ;;
  esac
done
if [[ -n $BOTS ]] && ! { [[ $BOTS =~ ^[0-9]+$ ]] && (( BOTS >= 1 && BOTS <= 9 )); }; then
  echo "--bots takes 1 to 9" >&2; exit 2
fi

say()  { printf '\n\033[1;32m==>\033[0m %s\n' "$*"; }
note() { printf '    %s\n' "$*"; }
die()  { printf '\n\033[1;31mError:\033[0m %s\n' "$*" >&2; exit 1; }

BIN="$HOME/.local/bin"
SHARE="$HOME/.local/share/mineagent-horizon"
STATE="$HOME/.local/state/mineagent-horizon"
CONFIG="$STATE/config.json"
RUN="${XDG_RUNTIME_DIR:-/tmp}/horizon-mineagent"
mkdir -p "$BIN" "$SHARE" "$STATE"
export PATH="$BIN:$PATH"

# ---------------------------------------------------------------- 0. checks
say "Checking this computer"
[[ $(uname -s) == Linux ]] || die "This package is for Linux. (Horizon itself also runs on macOS and Windows, but these scripts and the bot's control sockets are Linux-only.)"
[[ $(uname -m) == x86_64 ]] || die "This package targets x86_64 Linux (this is $(uname -m))."
for tool in curl tar sha256sum python3; do
  command -v "$tool" >/dev/null || die "Missing $tool. Install it with your package manager and run this again."
done
python3 -c 'import sys; sys.exit(sys.version_info < (3, 8))' || die "python3 3.8 or newer is needed"
[[ -n ${XDG_RUNTIME_DIR:-} ]] || note "XDG_RUNTIME_DIR is unset; sockets will go to /tmp/horizon-mineagent"
note "Linux x86_64, python3 $(python3 -c 'import platform;print(platform.python_version())')"

# ---------------------------------------------------------------- 0b. existing install
envval() { [[ -f $1 ]] && sed -n "s/^$2=//p" "$1" | tail -1 || true; }
PREV_ENV="$SHARE/package/VERSION.env"
prev_name=$(envval "$PREV_ENV" PACKAGE_NAME)
prev_commit=$(envval "$PREV_ENV" PORT_COMMIT)
prev_date=$(envval "$PREV_ENV" PORT_DATE)
cfgval() { python3 - "$CONFIG" "$1" <<'EOF'
import json,sys
try: v=json.load(open(sys.argv[1])).get(sys.argv[2])
except Exception: v=None
if isinstance(v,list): print("\n".join(v))
elif v is not None: print(v)
EOF
}
UPDATING=0
if [[ -f $CONFIG ]]; then
  UPDATING=1
  [[ -n $prev_commit ]] || prev_commit=$(cfgval portCommit)
  say "Updating an existing install"
  note "installed: ${prev_name:-unknown package} (commit ${prev_commit:0:10})"
  note "this one:  $PACKAGE_NAME (commit ${PORT_COMMIT:0:10})"
  if [[ -n $prev_commit && $PORT_COMMIT == "$prev_commit"* ]]; then
    note "same version: reinstalling (worlds, trust lists and settings are kept)"
  elif [[ ${prev_date:-0} =~ ^[0-9]+$ ]] && (( ${prev_date:-0} > PORT_DATE )); then
    ((ALLOW_DOWNGRADE)) || die "the installed package is newer than this one. Run the newer package's install.sh instead, or pass --allow-downgrade to go back on purpose."
    note "downgrading (--allow-downgrade)"
  fi
  prev_changes=""
  [[ -f $SHARE/package/CHANGES.txt ]] && prev_changes=$(cat "$SHARE/package/CHANGES.txt")
  prev_horizon=$(cfgval horizonVersion)
  mapfile -t prev_instances < <(cfgval instances)
  # Builds the old install used: removed after the update unless still in use.
  prev_builds=$(python3 - "$CONFIG" <<'EOF'
import json,sys
try: c=json.load(open(sys.argv[1]))
except Exception: c={}
s=set((c.get("nativeVersions") or {}).values())
if c.get("nativeVersion"): s.add(c["nativeVersion"])
print("\n".join(sorted(s)))
EOF
)
else
  prev_instances=()
fi

# Bots that are running now would keep the old build and lose their files when it is cleaned up.
live_bots() { python3 - "$RUN" "$@" <<'EOF'
import json,os,socket,sys
from pathlib import Path
run=Path(sys.argv[1]); want=set(sys.argv[2:])
for reg in sorted(run.glob("*.json")) if run.is_dir() else []:
    try: info=json.loads(reg.read_text())
    except Exception: continue
    inst=info.get("instance")
    if inst not in want: continue
    try:
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(1); s.connect(info.get("socket",""))
    except Exception: continue
    print(inst)
EOF
}
if ((UPDATING)) && ((${#prev_instances[@]})) && ! ((LAUNCHER_ONLY)); then
  mapfile -t live < <(live_bots "${prev_instances[@]}")
  if ((${#live[@]})); then
    ((STOP_RUNNING)) || die "these bots are running: ${live[*]}
       Quit them first (mineagent quit -i NAME), or run this again with --stop-running."
    for inst in "${live[@]}"; do
      note "quitting $inst"
      "$PKG/mineagent" quit -i "$inst" >/dev/null 2>&1 || true
    done
    for _ in $(seq 60); do
      mapfile -t live < <(live_bots "${live[@]}")
      ((${#live[@]})) || break
      sleep 1
    done
    ((${#live[@]} == 0)) || die "still running after 60 s: ${live[*]}. Close them and run this again."
    note "stopped"
  fi
fi

# ---------------------------------------------------------------- 1. launcher
say "Horizon launcher $LAUNCHER_VERSION"
have=""
if command -v horizon-launcher >/dev/null; then
  have=$(horizon-launcher --version 2>/dev/null | awk '{print $2}')
fi
if [[ $have == "$LAUNCHER_VERSION" ]]; then
  note "already installed ($(command -v horizon-launcher))"
else
  [[ -z $have ]] || note "found $have; installing the pinned $LAUNCHER_VERSION beside it"
  dl="$SHARE/download"
  mkdir -p "$dl"
  tarball="$dl/horizon-launcher-linux-x86_64-$LAUNCHER_VERSION.tar.gz"
  if [[ ! -s $tarball ]] || ! echo "$LAUNCHER_SHA256  $tarball" | sha256sum -c --status; then
    note "downloading $LAUNCHER_URL"
    curl -fL --retry 3 -o "$tarball.part" "$LAUNCHER_URL"
    mv "$tarball.part" "$tarball"
  fi
  echo "$LAUNCHER_SHA256  $tarball" | sha256sum -c --status || die "launcher checksum mismatch (expected $LAUNCHER_SHA256)"
  note "checksum OK"
  dest="$SHARE/launcher-$LAUNCHER_VERSION"
  rm -rf "$dest.new"
  mkdir -p "$dest.new"
  tar -xzf "$tarball" -C "$dest.new"
  rm -rf "$dest"
  mv "$dest.new" "$dest"
  ln -sfn "$dest/horizon-launcher" "$BIN/horizon-launcher"
  hash -r
  note "installed to $dest, linked as $BIN/horizon-launcher"
  # Launchers from older packages and their downloads are no longer linked anywhere.
  for old in "$SHARE"/launcher-*; do
    [[ -d $old && $old != "$dest" ]] && rm -rf "$old" && note "removed old $(basename "$old")"
  done
  find "$dl" -name 'horizon-launcher-*.tar.gz' ! -name "$(basename "$tarball")" -delete 2>/dev/null || true
fi
HL="$BIN/horizon-launcher"
[[ -x $HL ]] || HL=$(command -v horizon-launcher)

if ((PIN)); then
  # Keep the pinned Horizon build: the mod is compiled against its exact source.
  "$HL" settings install-new-versions off >/dev/null 2>&1 || true
  "$HL" settings prune-old-versions off >/dev/null 2>&1 || true
  note "auto-install and pruning of Horizon versions turned off (pass --no-pin to skip)"
fi

# ---------------------------------------------------------------- 2. account
say "Microsoft account"
accounts=$("$HL" account list --json 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); print(" ".join(a["name"] for a in d.get("accounts",[])))' || true)
if [[ -z $accounts ]]; then
  note "No account is signed in. Horizon needs one that owns Minecraft: Java Edition"
  note "(to download the game files, and for the bot to play online)."
  note "A code and a link will appear: open the link in any browser and enter the code."
  "$HL" account sign-in
  accounts=$("$HL" account list --json | python3 -c 'import json,sys; d=json.load(sys.stdin); print(" ".join(a["name"] for a in d.get("accounts",[])))')
  [[ -n $accounts ]] || die "Sign-in did not finish"
fi
note "signed in: $accounts"

# ---------------------------------------------------------------- 3. Horizon version
say "Horizon $HORIZON_VERSION (Minecraft 26.3)"
if "$HL" versions --installed --json | python3 -c "import json,sys; sys.exit(0 if '$HORIZON_VERSION' in json.load(sys.stdin)['installed'] else 1)"; then
  note "already installed"
else
  "$HL" install "$HORIZON_VERSION"
fi
note "preparing the game files (first time: downloads Minecraft 26.3 from Mojang for your account)"
if ! "$HL" prepare --version "$HORIZON_VERSION"; then
  "$HL" prepare --version "$HORIZON_VERSION" --download
fi
((LAUNCHER_ONLY)) && { say "Launcher-only install finished"; exit 0; }

# ---------------------------------------------------------------- 4. bot instances + mod build
say "Bot instances"
list_json=$("$HL" instance list --json)
inst_home() { python3 -c "import json,sys; d=json.loads(sys.argv[1]); print(next((i['home'] for i in d if i['id']==sys.argv[2]),''))" "$list_json" "$1"; }

# Keep the instances the install already uses (whatever their names), in order; new ones are
# mineagent-bot-N. An instance deleted since is recreated if it is a mineagent-bot-N, else dropped.
instances=()
for id in "${prev_instances[@]}"; do
  if [[ -n $(inst_home "$id") || $id =~ ^mineagent-bot-[0-9]+$ ]]; then
    instances+=("$id")
  else
    note "$id is in the config but no longer exists; dropping it"
  fi
done
want=${BOTS:-$(( ${#instances[@]} > 0 ? ${#instances[@]} : 1 ))}
if (( ${#instances[@]} > want )); then
  note "keeping ${instances[*]:0:want}; no longer managed (their folders and worlds are kept): ${instances[*]:want}"
  instances=("${instances[@]:0:want}")
fi
n=1
while (( ${#instances[@]} < want )); do
  id="mineagent-bot-$n"; n=$((n + 1))
  [[ " ${instances[*]} " == *" $id "* ]] || instances+=("$id")
done

SRC="$PKG/source/mod/mineagent"
[[ -f $SRC/horizon-mod.toml ]] || die "The package is missing source/mod/mineagent"
declare -A built=()
for id in "${instances[@]}"; do
  if [[ -z $(inst_home "$id") ]]; then
    "$HL" instance create "MineAgent Bot ${id##*-}" >/dev/null
    list_json=$("$HL" instance list --json)
    [[ -n $(inst_home "$id") ]] || die "created an instance for $id but the launcher gave it another id"
    note "created instance $id"
  fi
  note "building MineAgent for $id (first build downloads Horizon's mod SDK and Rust; later builds take seconds)"
  out=$("$HL" native-build "$SRC" --instance "$id" --version "$HORIZON_VERSION" --trust-native-code 2>&1) || { echo "$out"; die "the mod build failed for $id. Nothing was switched over: the bots still run the previous build."; }
  ver=$(grep -oE 'native-[0-9a-f]{7}-[0-9a-f]+' <<<"$out" | tail -1)
  [[ -n $ver ]] || { echo "$out"; die "could not read the build's version id"; }
  built[$id]=$ver
  note "$id -> $ver"
  home=$(inst_home "$id")
  mkdir -p "$home/config"
  # Fill in settings a newer package knows about, without touching ones already set.
  python3 - "$home/config/mineagent.json" "${TRUST[@]}" <<'EOF'
import json,os,sys
p=sys.argv[1]
defaults={"trustedUsernames":[],"trustedUuids":[],"trustedChatOnly":True,"directChatCommandsEnabled":True}
try: d=json.load(open(p))
except FileNotFoundError: d={}
except ValueError: sys.exit(f"{p} is not valid JSON; fix or delete it and run install.sh again")
for k,v in defaults.items(): d.setdefault(k,v)
names=d["trustedUsernames"]
for n in sys.argv[2:]:
    if n.lower() not in (x.lower() for x in names): names.append(n)
tmp=p+".tmp"; json.dump(d,open(tmp,"w"),indent=2); os.replace(tmp,p)
EOF
  # Don't pause when the window loses focus: the bot keeps playing in the background.
  opts="$home/options.txt"
  if [[ -f $opts ]]; then
    grep -q '^pauseOnLostFocus:' "$opts" && sed -i 's/^pauseOnLostFocus:.*/pauseOnLostFocus:false/' "$opts" || echo 'pauseOnLostFocus:false' >> "$opts"
  else
    echo 'pauseOnLostFocus:false' > "$opts"
  fi
done
# A plain client (no mod) for a person to spectate from.
if [[ -z $(inst_home mineagent-viewer) ]]; then
  "$HL" instance create "MineAgent Viewer" >/dev/null
  note "created instance mineagent-viewer (plain Horizon, for spectating)"
fi

# ---------------------------------------------------------------- 5. MCP server + CLI
# Everything below swaps files into place only after all builds succeeded, so a failed update
# leaves the previous install working.
say "Command-line tools"
put_bin() {  # atomic replace: a running MCP server keeps its old file until it restarts
  install -m755 "$1" "$BIN/.$2.new" && mv -f "$BIN/.$2.new" "$BIN/$2"
}
mcp_ok=0
if [[ -x $PKG/bin/mineagent-horizon-mcp ]] && "$PKG/bin/mineagent-horizon-mcp" --list-instances >/dev/null 2>&1; then
  put_bin "$PKG/bin/mineagent-horizon-mcp" mineagent-horizon-mcp
  mcp_ok=1
  note "installed the prebuilt mineagent-horizon-mcp"
else
  note "the prebuilt MCP server doesn't run here; building it from source"
  cargo=$(ls -d "$HOME"/.local/share/horizon-launcher/rust/*/bin/cargo 2>/dev/null | tail -1 || true)
  [[ -n $cargo ]] || cargo=$(command -v cargo || true)
  if [[ -n $cargo ]]; then
    CARGO_TARGET_DIR="$SHARE/build" "$cargo" build --release --manifest-path "$PKG/source/mcp/Cargo.toml" \
      && put_bin "$SHARE/build/release/mineagent-horizon-mcp" mineagent-horizon-mcp && mcp_ok=1
  fi
  ((mcp_ok)) || note "WARNING: no MCP server (only needed to drive the bot from an AI agent); everything else works"
fi
if [[ $(realpath "$PKG") == "$(realpath -m "$SHARE/package")" ]]; then
  note "running from the installed package; keeping it in place"
else
  rm -rf "$SHARE/package.new"
  mkdir -p "$SHARE/package.new"
  cp -a "$PKG/." "$SHARE/package.new/"
  if [[ -d $SHARE/package ]]; then
    rm -rf "$SHARE/package.prev"
    mv "$SHARE/package" "$SHARE/package.prev"
  fi
  mv "$SHARE/package.new" "$SHARE/package"
fi
ln -sfn "$SHARE/package/mineagent" "$BIN/mineagent"
chmod +x "$SHARE/package/mineagent"
note "installed: mineagent (CLI), docs at $SHARE/package/docs"
[[ -d $SHARE/package.prev ]] && note "previous package kept at $SHARE/package.prev (its install.sh --allow-downgrade rolls back)"

# ---------------------------------------------------------------- 6. config
[[ -f $CONFIG ]] && cp -p "$CONFIG" "$CONFIG.prev"
python3 - "$CONFIG" "$HORIZON_VERSION" "$PORT_COMMIT" "${instances[@]}" -- $(for k in "${!built[@]}"; do echo "$k=${built[$k]}"; done) <<'EOF'
import json,os,sys
args=sys.argv[1:]; sep=args.index("--")
path,hv,commit,*inst=args[:sep]; pairs=dict(a.split("=",1) for a in args[sep+1:])
try: cfg=json.load(open(path))
except Exception: cfg={}
cfg.update(horizonVersion=hv, portCommit=commit, instances=inst, viewerInstance="mineagent-viewer")
cfg["nativeVersions"]={i: pairs[i] for i in inst if i in pairs}
cfg["nativeVersion"]=pairs.get(inst[0])
tmp=path+".tmp"; json.dump(cfg,open(tmp,"w"),indent=2); os.replace(tmp,path)
EOF

# ---------------------------------------------------------------- 7. clean up after an update
if ((UPDATING)); then
  say "Cleaning up"
  new_builds=" ${built[*]} "
  in_use=$("$HL" instance list --json | python3 -c 'import json,sys; print(" ".join(i.get("version") or "" for i in json.load(sys.stdin)))')
  removed=0
  while read -r b; do
    [[ -z $b || $new_builds == *" $b "* || " $in_use " == *" $b "* ]] && continue
    if ((KEEP_OLD_BUILDS)); then
      note "kept old build $b (--keep-old-builds; remove with: horizon-launcher remove $b)"
    elif "$HL" remove "$b" >/dev/null 2>&1; then
      note "removed old build $b"; removed=$((removed + 1))
    else
      note "could not remove old build $b (remove it later with: horizon-launcher remove $b)"
    fi
  done <<<"${prev_builds:-}"
  ((removed)) || ((KEEP_OLD_BUILDS)) || note "no old builds to remove"
  if [[ -n ${prev_horizon:-} && $prev_horizon != "$HORIZON_VERSION" ]]; then
    note "the previous Horizon $prev_horizon is still installed; if nothing else uses it:"
    note "  horizon-launcher remove $prev_horizon"
  fi
fi

if ((REGISTER_MCP)) && ((mcp_ok)) && command -v claude >/dev/null; then
  if claude mcp get mineagent-horizon >/dev/null 2>&1; then
    note "MCP server 'mineagent-horizon' is already registered with Claude Code (same path, now the new binary)"
  else
    claude mcp add -s user mineagent-horizon -- "$BIN/mineagent-horizon-mcp" && note "registered MCP server 'mineagent-horizon' with Claude Code"
  fi
fi

case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) note "Add ~/.local/bin to your PATH (e.g. in ~/.bashrc) to run 'mineagent' directly.";; esac

say "Done"
if ((UPDATING)); then
  echo "    Updated:  ${prev_name:-previous install} -> $PACKAGE_NAME"
  if [[ -n ${prev_changes:-} && -f $SHARE/package/CHANGES.txt ]]; then
    new=$(grep -vxF -f <(printf '%s\n' "$prev_changes") "$SHARE/package/CHANGES.txt" || true)
    if [[ -n $new ]]; then
      echo "    New since the installed package:"
      head -n 20 <<<"$new" | sed 's/^/      /'
      (( $(wc -l <<<"$new") > 20 )) && echo "      ... (full list in $SHARE/package/CHANGES.txt)"
    fi
  fi
  echo "    Restart running AI-agent sessions (Claude Code etc.) to load the new MCP server."
fi
cat <<EOF
    Bots:     ${instances[*]}
    Try:      mineagent play --new-world          # start bot 1 in a fresh world
              mineagent goal credits --fresh      # ...and tell it to beat the game
              mineagent watch                     # follow along in the terminal
    In game:  F8 toggles the debug overlay (click into the window first), or type /mineagent-overlay
    Docs:     $SHARE/package/README.md
EOF
