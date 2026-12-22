#!/usr/bin/env bash
# Run every offline test suite (no game needed). This is what CI runs.
#   scripts/test.sh            # core + mcp + python
#   scripts/test.sh core|mcp|python ...   # only some suites
# Extra args after -- go to the core `cargo test` (e.g. scripts/test.sh core -- canopy).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
suites=() extra=()
while (($#)); do
  case "$1" in
    --) shift; extra=("$@"); break ;;
    core|mcp|python) suites+=("$1") ;;
    -h|--help) sed -n '2,5p' "$0"; exit 0 ;;
    *) echo "Unknown suite $1 (core, mcp, python)" >&2; exit 2 ;;
  esac
  shift
done
((${#suites[@]})) || suites=(core mcp python)
for s in "${suites[@]}"; do
  case "$s" in
    core)
      echo "==> core (mineagent-core: simulator, policies, brain)"
      cargo test --release --manifest-path "$ROOT/mod/mineagent/src/core/Cargo.toml" "${extra[@]}" ;;
    mcp)
      echo "==> mcp (mineagent-horizon-mcp)"
      cargo test --release --manifest-path "$ROOT/mcp/Cargo.toml" ;;
    python)
      echo "==> python (tools/qa offline fixtures)"
      (cd "$ROOT/tools/qa" && python3 -m unittest discover -p '*_test.py') ;;
  esac
done
echo "All requested suites passed."
