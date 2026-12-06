# forge: one compile door for every Rust project

Every Rust project of the fleet compiles through ONE tool, the way every test bench runs through assay.
Before forge: one copy of a "compile in RAM" script per project, sharing only a kernel mutex. None knew
what the others left on the RAM disk, so nobody could evict what sleeps, and every fix was written N times.

    forge build --tests -q -p x      any cargo command, its arguments passed as they are
    forge test -q -p x               (build the tests first, in a separate call)
    forge --status                   settings, what the machine has left, idle projects, the lock
    forge --print-target             the build directory alone, for scripts that run what they built
    forge --check                    the settings read whole
    forge --hold-lock                the machine lock alone, held until stdin closes (wrappers)

Exit codes: cargo's own; 4 refused (lock held, drive missing, settings); 5 over the size ceiling;
6 over the time budget (cargo's own tree stopped); 7 cut under a floor. 4 and 6 are the codes of the
scripts forge replaced: their callers kept working unchanged.

## Settings: two files, every key required
- The MACHINE file says where builds live on this machine: `forge-machine.conf` beside the forge
  executable, or the file `FORGE_MACHINE_CONF` names. `{name}` in a value becomes the project's name.
- The PROJECT's `forge.conf` (found from the current folder upwards) names the project and its `workdir`,
  and may repeat any machine key to override it. It never carries a machine path: public repositories
  ship it.
- `FORGE_<KEY>` (upper case, `-` becomes `_`) overrides one key for one run.
- A key missing, unknown, repeated or malformed is a named refusal, never a default.

| key | meaning |
| --- | --- |
| `name` | the project (letters, digits, `-`, `_`): journal, eviction, `{name}` |
| `workdir` | where cargo runs, relative to `forge.conf` |
| `target` | the build directory (`CARGO_TARGET_DIR`) |
| `temp` | TEMP, TMP and TMPDIR of the build |
| `lock` | the machine-wide lock: a Windows kernel mutex name; a `flock` file on Unix |
| `budget-s` | wall-clock budget of one cargo run |
| `floor-disk-mb`, `floor-ram-mb`, `floor-commit-mb` | floors, 0 = not watched |
| `ceiling-mb` | size ceiling of the build directory without `incremental`, or `none` |
| `cache` | library cache folder (survives the RAM disk), or `none` |
| `evict-root` | folder of every project's build directory, or `none` (never evict) |
| `runner` | command started INSTEAD of cargo, the cargo arguments appended (words split on spaces), or `none` |
| `make-room` | commands that give memory back, `;` between them, tried in order under a floor, or `none` |
| `linux` | how this machine runs a Linux command: `none` (directly) or a prefix (`wsl -d archlinux -u root --`); `{linux}` in any value is replaced by it |

`runner` is for a build that runs elsewhere (a WSL distribution, a container) while the floors that
matter are this machine's: forge keeps the lock, floors, budget and eviction here. Every child sees
`FORGE_LOCK_HELD=<lock>` (carried across WSL by `WSLENV` on Windows): a wrapper that takes the same lock
must not take it again, or it waits for itself. `forge --hold-lock` believes that claim only while the
lock is really held, so a stale variable never lets a second build through.

A build dies with forge, however forge dies (Ctrl-C, `timeout`, `kill -9`): on Unix a guard (`forge --guard`,
started by forge, never by hand) leads the build's process group and kills it when its pipe from forge
closes; on Windows forge sits in a job object the kernel closes with it. No orphan build keeps running.

## A plain `cargo` under the same lock (Linux, WSL)
`sudo sh tools/cargo-lock.sh` wraps the distribution's `/usr/bin/cargo`: every cargo (an agent, an editor, a
script) waits for the machine lock through `forge --hold-lock` (`forge.exe` first under WSL: the Windows
lock, shared with every build of the PC), and holds it until the last process of the build is gone, killed
included. No forge or no lock = refused with 4, never run unlocked. A pacman hook reinstalls it after a rust
upgrade; `CARGO_LOCK_JOBS` caps the jobs (default 4). `sudo sh tools/cargo-lock-test.sh <user>` proves it on
the machine (held while cargo runs, freed on kill, shared between users); the CI runs both on Linux.

## Memory: one machine, one RAM disk, many projects
- One build at a time on the machine: the lock is the kernel's, released if forge dies. On Windows it is
  the same mutex Nekora and the coquille's WSL cargo wrapper take: no two builds share the RAM disk.
- Floors are checked before cargo starts and every second while it runs. Under a floor forge first gives
  room back by evicting IDLE projects' build directories, least recently built first (the `.forge-last`
  stamp), never its own, never `tmp`; a turn that evicted something never cuts. Then it runs `make-room`,
  measuring after each command; the first turn that made room never cuts (memory given back arrives in
  the next seconds). Only when nothing is left to give does it refuse (before start, 4) or stop ITS OWN
  cargo tree (7).
- Eviction is on demand, never by a clock: an idle project costs nothing until someone needs the room.
- The library cache is restored only into an empty build directory and rewritten only when its
  fingerprint (Cargo.lock, every manifest, `.cargo/config.toml`, `rustc -vV`, RUSTFLAGS) changes, without
  `incremental`: the SSD receives a write only when dependencies change.

## Layout
- `crates/forge-config`: the two-layer settings (pure).
- `crates/forge-decide`: floors, eviction order, fingerprint, what the cache leaves out, exit codes (pure).
- `crates/forge-os`: the ONLY OS knowledge (lock, memory and disk counters, process group, tree copy).
- `crates/forge`: the binary, which only assembles; `tests/door.rs` drives the real binary.
- `crates/stack-plan` (pure) and `crates/stack`: the installer and checker of the project stack.

## Install
    cargo install --git https://github.com/zenonlab/forge forge stack
    cargo install --git https://github.com/zenonlab/assay assay      (the gates `stack` runs)
Then write `forge-machine.conf` beside the forge executable (keys below) for this machine.

## stack: what every Rust project carries
    stack install --public | --private [--build-own "<reason>"]   once, in a new Rust project
    stack check                                                   red while a piece is missing
    stack fleet [--hook] [--exceptions <file>] <folder>...        every Rust repository under the folders
`stack.conf` (closed keys) declares visibility, the shared gates (`assay gates`) run before every commit,
the commit language and the build (forge, or a declared own script). A public project carries every gate
and English commits; a private one writes the reason of each gate it leaves out. The install is
idempotent: it merges one line into `.githooks/pre-commit` and `commit-msg`, sets `core.hooksPath` and
keeps the hooks LF (`.gitattributes`).
`stack fleet` runs `stack check` on every git repository tracking a Cargo.toml directly under the folders,
all at once: red on a gap, on an exception for a complete or missing repository, and when it found none.
Exceptions: `<repository folder> protection <reason>` per line. `--hook` prints to stdout and exits 0,
for a session-start hook whose harness reads stdout only then.

Zero external crates. `forge.conf` here makes forge build itself. Contract: `CONTRACT.md`.
Work list: `BACKLOG.md`.
