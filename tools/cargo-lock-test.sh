#!/bin/sh
# Proof of an INSTALLED cargo wrapper (tools/cargo-lock.sh), on the machine itself: run as root.
#   sh tools/cargo-lock-test.sh [other-user]
# Checks, each a refusal by name when it fails:
#   1. /usr/bin/cargo is the wrapper and answers;
#   2. while a wrapped cargo runs, the machine lock is HELD (another `forge --hold-lock` has to wait), and
#      that cargo runs the arbiter's jobs, never the caller's;
#   3. the moment that cargo is killed (-9), the lock is free again;
#   4. with [other-user]: a cargo run by that user holds the SAME lock root waits on (one lock per machine,
#      whoever created its file).
# The long cargo is an external subcommand that waits on a named pipe: no build, no delay, no network.
set -u
fail() { echo "cargo-lock-test: FAILED: $1" >&2; exit 1; }
forge=$(command -v forge.exe || command -v forge) || fail "forge not on the PATH"
grep -q forge-cargo-lock /usr/bin/cargo || fail "/usr/bin/cargo is not the wrapper"
case "$forge" in *.exe) [ "$(readlink -f /usr/local/bin/forge)" = "$(readlink -f "$forge")" ] || fail "under WSL, forge is not $forge (cargo-lock.sh links it)" ;; esac
cargo --version > /dev/null || fail "the wrapped cargo does not answer"
d=$(mktemp -d /tmp/cargo-lock-test.XXXXXX); chmod 755 "$d"; mkdir "$d/bin"; mkfifo -m 666 "$d/go" "$d/up"
# cargo-wait announces itself on a named pipe, then waits: the test reacts to that EVENT (no polling); the
# bound only names a cargo that never starts (refused, or blocked on a lock someone else holds).
# Whatever happens (a refusal included), no waiting cargo and no folder is left behind.
trap 'pkill -9 -f "$d/bin/cargo-wait" 2>/dev/null; rm -rf "$d"' EXIT
printf '#!/bin/sh\necho "$CARGO_BUILD_JOBS" > %s/up\nread x < %s/go\n' "$d" "$d" > "$d/bin/cargo-wait"; chmod 755 "$d/bin/cargo-wait"
# The caller asks 999 jobs: the wrapper MUST run cargo with the arbiter's (1 to the cores), never the caller's.
running() {
  j=$(timeout 5 sh -c "read -r j < '$d/up' && echo \$j") || return 1
  case "$j" in ''|*[!0-9]*) fail "the wrapped cargo got no jobs from the arbiter ('$j')" ;; esac
  [ "$j" -ge 1 ] && [ "$j" -le "$(nproc)" ] || fail "the wrapped cargo runs $j jobs, not the arbiter's (1 to $(nproc))"
}
held_now() { timeout 2 "$forge" --hold-lock < /dev/null > /dev/null 2>&1; [ $? = 124 ]; }
check() { # $1 = who runs the long cargo ("" = root)
  if [ -n "$1" ]; then su "$1" -s /bin/sh -c "CARGO_BUILD_JOBS=999 PATH=$d/bin:/usr/bin:/bin cargo wait" & else CARGO_BUILD_JOBS=999 PATH="$d/bin:$PATH" cargo wait & fi
  running || fail "the wrapped cargo${1:+ of $1} never started"
  held_now || fail "the lock is FREE while a cargo${1:+ of $1} runs"
  pkill -9 -f "$d/bin/cargo-wait"; wait
  timeout 3 "$forge" --hold-lock < /dev/null | grep -q HELD || fail "the lock stayed held after the cargo${1:+ of $1} was killed"
}
check ""
echo "cargo-lock-test: held while cargo runs, free once it is killed"
if [ -n "${1:-}" ]; then
  check "$1"
  echo "cargo-lock-test: a cargo of $1 holds the same lock as root"
fi
echo "cargo-lock-test: OK"
