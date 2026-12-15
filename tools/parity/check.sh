#!/usr/bin/env bash
# Run from any directory. Only the local reference snapshot and installed compilers are used.
set -euo pipefail
cd "$(dirname "$0")/../.."
ref=reference/fleet-20261215
jar="$ref/build/libs/mineagent-bridge-0.1.0.jar"
echo "ef0e9f4296d986a369d4a38588bd7550b93840ea9dbd46f924f2dff1ecab8ff8  $jar" | sha256sum -c -
(cd "$ref" && sha256sum --quiet -c SHA256SUMS)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
java_home=${JAVA25_HOME:-/usr/lib/jvm/java-25-openjdk}
for suite in discovery fleet; do
    rustc --edition 2024 -A dead_code --test "tools/parity/$suite.rs" -o "$work/test-$suite"
    "$work/test-$suite" --quiet
done
node tools/parity/discovery.mjs
rustc --edition 2024 -A dead_code -O tools/parity/fleet.rs -o "$work/replay"
"$java_home/bin/javac" -proc:none -cp "$jar" -d "$work" tools/parity/FleetOracle.java
"$java_home/bin/java" -cp "$jar:$work" FleetOracle | "$work/replay"
