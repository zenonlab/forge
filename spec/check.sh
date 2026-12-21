#!/bin/sh
# Model-check forge's concurrent protocols with TLC. Usage: TLA2TOOLS=<path to tla2tools.jar> sh spec/check.sh
# Building.tla (F6b, F6c: a build directory is never emptied under a running build). Today's rules MUST pass;
# each negative check (one rule of today removed) MUST FAIL, or the model proves
# nothing. Exit 0 only when all answer so.
set -u
[ -n "${TLA2TOOLS:-}" ] && [ -f "$TLA2TOOLS" ] || { echo "REFUSED: TLA2TOOLS must name tla2tools.jar"; exit 2; }
command -v java > /dev/null || { echo "REFUSED: java not found (TLC needs Java 11 or later)"; exit 2; }
cd "$(dirname "$0")" || exit 2
out=${TMPDIR:-/tmp}/forge-tlc.$$
mkdir -p "$out"
rc=0
tlc() { java -XX:+UseParallelGC -cp "$TLA2TOOLS" tlc2.TLC -workers auto -metadir "$out/$2" -config "$2.cfg" "$1.tla" > "$out/$2.log" 2>&1; }
for pair in Building:Building; do
  m=${pair%%:*}; c=${pair#*:}
  tlc "$m" "$c"; e=$?
  if [ "$e" -eq 0 ]; then echo "$c: GREEN ($(grep -o '[0-9,]* distinct states found' "$out/$c.log" | head -n 1))"
  else echo "$c: RED (exit $e): $(grep -m 1 -E 'Error|violated|Deadlock' "$out/$c.log")"; rc=1; fi
done
for pair in Building:BuildingUnlink Building:BuildingTempFirst; do
  m=${pair%%:*}; c=${pair#*:}
  tlc "$m" "$c"; e=$?
  if [ "$e" -ne 0 ] && grep -q -E "is violated|were violated|Deadlock reached" "$out/$c.log"; then echo "$c: failed as it must ($(grep -m 1 -E "violated|Deadlock" "$out/$c.log"))"
  elif [ "$e" -ne 0 ]; then echo "$c: BROKEN, failed for another reason than a violation: $(grep -m 1 -E "Error" "$out/$c.log")"; rc=1
  else echo "$c: BLIND, the negative check passed (the model proves nothing)"; rc=1; fi
done
echo "logs: $out"
exit "$rc"
