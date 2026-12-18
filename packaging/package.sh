#!/usr/bin/env bash
# Build a self-contained MineAgent-for-Horizon zip from the port's git repository.
#
#   ./package.sh                                  # from the repo this script lives in, at live-fixes
#   ./package.sh --ref some-branch-or-sha
#   ./package.sh --source /path/to/repo --ref HEAD
#   ./package.sh --check                          # also run the core tests before packaging
#
# Output: dist/mineagent-horizon-<date>-<shortsha>.zip (and dist/latest.zip -> it).
# Only COMMITTED work is packaged (git archive), so half-finished edits in the working tree never
# leak into a release. Commit or stash first; the script warns when the tree is dirty.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SOURCE="${MINEAGENT_SOURCE:-$(git -C "$HERE" rev-parse --show-toplevel)}"
REF="live-fixes"
CHECK=0
while (($#)); do
  case "$1" in
    --source) SOURCE=${2:?}; shift 2 ;;
    --ref) REF=${2:?}; shift 2 ;;
    --check) CHECK=1; shift ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "Unknown option $1" >&2; exit 2 ;;
  esac
done

# Pins. Bump these together when moving the port to a newer Horizon (and update horizon-mod.toml).
LAUNCHER_VERSION=0.2.110
LAUNCHER_URL="https://github.com/horizon-rust/horizon/releases/download/launcher%40${LAUNCHER_VERSION}/horizon-launcher-linux-x86_64.tar.gz"
LAUNCHER_SHA256=1d5b42bde5f8bf3618e179ef718f50a1eeea61144519d13cf8ce0e063750d0ab
HORIZON_VERSION=nightly-2026-12-13-7ec3f5b

git -C "$SOURCE" rev-parse --git-dir >/dev/null || { echo "Not a git repo: $SOURCE" >&2; exit 1; }
COMMIT=$(git -C "$SOURCE" rev-parse "$REF^{commit}")
SHORT=${COMMIT:0:10}
SUBJECT=$(git -C "$SOURCE" log -1 --format=%s "$COMMIT")
DATE=$(git -C "$SOURCE" log -1 --format=%cd --date=format:%Y%m%d "$COMMIT")
NAME="mineagent-horizon-$DATE-$SHORT"
echo "Packaging $SOURCE @ $REF ($SHORT: $SUBJECT)"
if [[ -n $(git -C "$SOURCE" status --porcelain 2>/dev/null) ]] && [[ $(git -C "$SOURCE" rev-parse HEAD) == "$COMMIT" ]]; then
  echo "Note: $SOURCE has uncommitted changes; they are NOT included (only $SHORT is)."
fi
pin=$(git -C "$SOURCE" show "$COMMIT:mod/mineagent/horizon-mod.toml" | sed -n 's/^horizon = "\(.*\)"/\1/p')
[[ $HORIZON_VERSION == *"-${pin:0:7}" ]] || { echo "horizon-mod.toml pins Horizon $pin but HORIZON_VERSION is $HORIZON_VERSION: update the pins at the top of package.sh" >&2; exit 1; }

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
STAGE="$WORK/$NAME"
mkdir -p "$STAGE/source" "$STAGE/bin"

# 1. Sources (committed only). Evidence logs and machine-specific QA harnesses stay out.
git -C "$SOURCE" archive "$COMMIT" mod mcp skills docs README.md | tar -x -C "$STAGE/source"
rm -rf "$STAGE/source/docs/results"
mv "$STAGE/source/README.md" "$STAGE/source/PORT-README.md"
# Stamp the commit into the mod, so every incident it saves names the exact source.
printf '// Written by packaging/package.sh with the commit a package was built from; "dev" in a checkout.\npub const BUILD_COMMIT: &str = "%s";\n' "$COMMIT" \
  > "$STAGE/source/mod/mineagent/src/core/src/build_commit.rs"

# 2. Optional test run on exactly these sources.
CARGO=$(ls -d "$HOME"/.local/share/horizon-launcher/rust/*/bin/cargo 2>/dev/null | tail -1 || command -v cargo)
if ((CHECK)); then
  echo "Running core tests..."
  CARGO_TARGET_DIR="$HERE/.build/core" "$CARGO" test --release --quiet --manifest-path "$STAGE/source/mod/mineagent/src/core/Cargo.toml" 2>&1 | grep -E "^test result|FAILED|panicked" | tail -5
fi

# 3. Prebuilt MCP server (x86_64 Linux; install.sh rebuilds it from source if this one can't run).
echo "Building mineagent-horizon-mcp..."
CARGO_TARGET_DIR="$HERE/.build/mcp" "$CARGO" build --release --quiet --manifest-path "$STAGE/source/mcp/Cargo.toml"
install -m755 "$HERE/.build/mcp/release/mineagent-horizon-mcp" "$STAGE/bin/"
strip "$STAGE/bin/mineagent-horizon-mcp" 2>/dev/null || true

# 4. Scripts, docs, scenarios.
cp -a "$HERE/payload/." "$STAGE/"
find "$STAGE" -name __pycache__ -prune -exec rm -rf {} +
chmod +x "$STAGE/install.sh" "$STAGE/mineagent"
cat > "$STAGE/VERSION.env" <<EOF
# Written by package.sh. install.sh reads these pins.
PACKAGE_NAME=$NAME
PORT_COMMIT=$COMMIT
PORT_DATE=$(git -C "$SOURCE" log -1 --format=%ct "$COMMIT")
PORT_SUBJECT=$(printf '%q' "$SUBJECT")
PACKAGED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
LAUNCHER_VERSION=$LAUNCHER_VERSION
LAUNCHER_URL=$LAUNCHER_URL
LAUNCHER_SHA256=$LAUNCHER_SHA256
HORIZON_VERSION=$HORIZON_VERSION
HORIZON_COMMIT=$pin
EOF
git -C "$SOURCE" log --format='%h %ad %s' --date=short -n 40 "$COMMIT" > "$STAGE/CHANGES.txt"

# 5. Zip.
mkdir -p "$HERE/dist"
OUT="$HERE/dist/$NAME.zip"
rm -f "$OUT"
(cd "$WORK" && zip -qr -X "$OUT" "$NAME")
ln -sfn "$NAME.zip" "$HERE/dist/latest.zip"
(cd "$HERE/dist" && sha256sum "$NAME.zip") | tee "$OUT.sha256"
echo "Wrote $OUT ($(du -h "$OUT" | cut -f1))"
