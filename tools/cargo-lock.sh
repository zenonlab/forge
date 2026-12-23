#!/bin/sh
# Installs the cargo wrapper of a Linux system: ONE build at a time on the machine, under forge's machine lock.
# Run as root: sh tools/cargo-lock.sh            (the jobs of each build: forge's memory arbiter)
# Why: builds started at once exhaust the machine's memory (measured on the author's PC: 5 builds at once,
# 3 GB free of 32, frozen until a reboot). forge serialises the builds it starts; this wrapper puts a plain
# `cargo` (an agent, an editor, a script) under the SAME lock.
# How:
#   - /usr/bin/cargo becomes the wrapper; the distribution's cargo is kept as /usr/bin/cargo.real.
#   - The wrapper runs `forge --hold-lock`: native Linux = `forge` (flock of forge's lock); WSL = `forge.exe`
#     first (the WINDOWS machine lock, shared with every build of the PC). Either from the PATH, never a path.
#   - FAIL-CLOSED: no forge, no machine file or no lock = the build is REFUSED with code 4, never run unlocked.
#   - The lock dies with the build: forge reads its stdin from a named pipe that the wrapper opens like a file
#     and keeps across `exec` of the real cargo (bash closes coprocess fds on exec: measured, the lock was free
#     while cargo ran). Cargo and every process it starts hold the pipe; the last one gone, forge releases.
#   - LOCK HANDED DOWN: a build forge started itself carries FORGE_LOCK_HELD (WSLENV under WSL); forge believes
#     it only while the lock is really held, so its own child never deadlocks on it.
#   - pacman: a hook reinstalls the wrapper after every rust upgrade (the upgrade rewrites /usr/bin/cargo).
# Only the distribution's /usr/bin/cargo is wrapped: a rustup cargo found first on the PATH is refused by name.
set -e
self=/usr/local/sbin/forge-cargo-lock
marker=forge-cargo-lock
[ "$(id -u)" = 0 ] || { echo "cargo-lock: run as root" >&2; exit 4; }
first=$(command -v cargo || true); [ -n "$first" ] && first=$(readlink -f "$first")
[ "$first" = "$(readlink -f /usr/bin/cargo)" ] || { echo "cargo-lock: the cargo first on the PATH is ${first:-none}, not the distribution's /usr/bin/cargo; nothing wrapped" >&2; exit 4; }
command -v forge.exe >/dev/null || command -v forge >/dev/null || echo "cargo-lock: WARNING forge not on this PATH: every cargo build is refused until it is (README, Install)" >&2
# Earlier unversioned wrappers of the author's machine: their real cargo is taken over, their files removed.
if [ -x /usr/bin/cargo.seul ] && [ ! -e /usr/bin/cargo.real ]; then mv -f /usr/bin/cargo.seul /usr/bin/cargo.real; fi
rm -f /usr/bin/cargo.seul /usr/local/sbin/verrou-cargo /etc/pacman.d/hooks/verrou-cargo.hook /usr/local/sbin/forge-wsl-cargo-lock /etc/pacman.d/hooks/forge-wsl-cargo-lock.hook
if ! grep -q -e "$marker" -e 'forge-wsl-cargo-lock' -e 'cargo-une-a-la-fois' /usr/bin/cargo 2>/dev/null; then
  mv -f /usr/bin/cargo /usr/bin/cargo.real
fi
[ -x /usr/bin/cargo.real ] || { echo "cargo-lock: no real cargo (/usr/bin/cargo.real)" >&2; exit 4; }
tmp=$(mktemp /usr/bin/.cargo.XXXXXX)
cat > "$tmp" <<'WRAPPER'
#!/bin/sh
# forge-cargo-lock: written by forge's tools/cargo-lock.sh. NEVER call cargo.real directly.
refuse() { echo "cargo lock: $1, build refused" >&2; exit 4; }
# forge's place, measured by the installer (a PATH search under WSL walks the Windows folders: 70 ms per
# cargo, measured); the PATH only when forge has moved since.
forge='@FORGE@'
[ -x "$forge" ] || forge=$(command -v forge.exe || command -v forge) || refuse "forge not on the PATH"
d=$(mktemp -d "${TMPDIR:-/tmp}/cargo-lock.XXXXXX") || refuse "no temporary folder"
mkfifo "$d/in" "$d/out" || { rm -rf "$d"; refuse "no named pipe"; }
"$forge" --hold-lock < "$d/in" > "$d/out" &
# ⚠️ Plain numbered fds opened on files: they survive exec (bash closes coprocess fds, measured).
exec 8> "$d/in" 7< "$d/out"
rm -rf "$d"
IFS= read -r held <&7 || held=
exec 7<&-
# The jobs are the ARBITER's (`HELD <jobs>`: what the memory left allows), never a number fixed here; under
# a forge that holds the place, the jobs it handed down.
case "$held" in
  'HELD (by forge)') [ -n "${CARGO_BUILD_JOBS:-}" ] || refuse "the forge holding the lock handed down no CARGO_BUILD_JOBS" ;;
  HELD\ [1-9]*) CARGO_BUILD_JOBS=${held#HELD }; export CARGO_BUILD_JOBS ;;
  *) refuse "forge --hold-lock did not take the machine lock (${held:-no answer})" ;;
esac
# Under WSL a project in a folder of the PC lies below the Windows user's cargo config, whose `rustc-wrapper` is the
# Windows door, a program that does not run here: every build died « never executed » (2026-12-23). THIS wrapper is the
# door on this side and holds a place already, so that one is lifted; a wrapper the caller named stays.
case "$forge" in *.exe) RUSTC_WRAPPER=${RUSTC_WRAPPER-}; export RUSTC_WRAPPER ;; esac
exec /usr/bin/cargo.real "$@"
WRAPPER
found=$(command -v forge.exe || command -v forge || true)
case "$found" in *"'"*|*'|'*) found= ;; esac
sed -i -e "s|@FORGE@|$found|" "$tmp"
chmod 755 "$tmp"
mv -f "$tmp" /usr/bin/cargo
[ "$0" = "$self" ] || install -m 755 "$0" "$self"
# Under WSL the machine's door is Windows' forge.exe: `forge` there MUST be that one too (stack check, scripts).
# A Linux forge under WSL has no machine file of this machine and another lock (seen 06/12: every check refused).
case "$found" in *.exe) ln -sf "$found" /usr/local/bin/forge ;; esac
if [ -d /etc/pacman.d ]; then
  mkdir -p /etc/pacman.d/hooks
  cat > /etc/pacman.d/hooks/forge-cargo-lock.hook <<HOOK
[Trigger]
Operation = Install
Operation = Upgrade
Type = Path
Target = usr/bin/cargo

[Action]
Description = Reinstalling forge's one-build-at-a-time cargo wrapper
When = PostTransaction
Exec = $self
HOOK
fi
echo "cargo-lock: installed (/usr/bin/cargo -> /usr/bin/cargo.real, jobs from the arbiter, lock through $(command -v forge.exe || command -v forge))"
