# forge: one compile door for every Rust project

Every Rust project of the fleet compiles through ONE tool, the way every test bench runs through assay.
Before forge: one copy of a "compile in RAM" script per project, sharing only a kernel mutex. None knew
what the others left on the RAM disk, so nobody could evict what sleeps, and every fix was written N times.

    forge build --tests -q -p x      any cargo command, its arguments passed as they are
    forge test -q -p x               (build the tests first, in a separate call)
    forge --status                   settings, what the machine has left, the project's need, builds running
    forge --print-target             the build directory alone, for scripts that run what they built
    forge --evict-idle               the machine watcher: idle build directories go while a floor is crossed,
                                     and they are leased to the memory door (admit hold)
    forge --evict-idle all           the lease's release: every idle build directory goes, a held one never
    forge --install <bin> <folder>   copies target/release/<bin> into <folder>: the installed one renamed aside,
                                     every old copy the OS lets go of removed, the held ones said; refused (4)
                                     when a source of the project (.rs, Cargo.toml/lock) is newer than it;
                                     installing forge completes the machine file beside it (--fill-machine);
                                     a `forge-mirrors.conf` beside the installed binary names the copies
                                     elsewhere (`<folder> | <command>` per line): a copy that differs is refreshed
                                     by its command once, still different = MIRROR STALE, exit 4
    forge --fill-machine <file>      adds every optional key the machine file lacks, OFF, and says which;
                                     a required key missing is a named refusal
    forge --check                    the settings read whole
    forge --hold-lock                one build place alone, held until stdin closes (wrappers)

Exit codes: cargo's own; 4 refused (drive missing, settings, floors before start); 5 over the size
ceiling; 6 over the time budget (cargo's own tree stopped); 7 cut under a floor or memory pressure; 3 gave up waiting past the door's `wait-limit-s` (the machine was busy:
UNKNOWN to a bench, never a failure). 4 and 6 are the codes of the
scripts forge replaced: their callers kept working unchanged.

## Settings: two files, every key required
- The MACHINE file says where builds live on this machine: `forge-machine.conf` beside the forge
  executable, or the file `FORGE_MACHINE_CONF` names. `{name}` in a value becomes the project's name.
- The PROJECT's `forge.conf` (found from the current folder upwards) names the project and its `workdir`,
  and may repeat any machine key to override it. It never carries a machine path: public repositories
  ship it.
- `FORGE_<KEY>` (upper case, `-` becomes `_`) overrides one key for one run.
- A key missing, unknown, repeated or malformed is a named refusal, never a default.
- Every key is either REQUIRED (no value fits every machine: paths, lock, floors, budget, rank) or OPTIONAL with
  ONE off value (`forge_config::OFF`). `forge --fill-machine` writes the missing optional ones, off, into a machine
  file, and `forge --install forge` runs it with the binary it just installed: a new key never makes an existing
  machine refuse its builds. Tests and installers write the required keys only and let forge complete the rest.

| key | meaning |
| --- | --- |
| `name` | the project (letters, digits, `-`, `_`): journal, eviction, `{name}` |
| `workdir` | where cargo runs, relative to `forge.conf` |
| `target` | the build directory (`CARGO_TARGET_DIR`) |
| `temp` | TEMP, TMP and TMPDIR of the build |
| `lock` | the machine's arbiter lock (a Windows kernel mutex name; a `flock` file on Unix) and the stem of its build places |
| `budget-s` | wall-clock budget of one cargo run |
| `floor-disk-mb`, `floor-commit-mb` | floors, 0 = not watched. The memory kept for the human is not a key of forge: it is `floor-mb` of the memory door's machine file (admit), one reserve for the whole machine |
| `ceiling-mb` | size ceiling of the build directory without `incremental`, or `none` |
| `cache` | library cache folder (survives the RAM disk), or `none` |
| `evict-root` | folder of every project's build directory, or `none` (never evict) |
| `runner` | command started INSTEAD of cargo, the cargo arguments appended (words split on spaces), or `none` |
| `make-room` | commands that give memory back, `;` between them, tried in order under a floor, or `none` |
| `bring-drive` | command that brings the build drive back when it is gone (a RAM disk the OS took away), run only while memory is above the floors, or `none` (refused) |
| `ceiling-exit` | exit code by which the runner says the build hit the memory door's ceiling out of forge's sight (a WSL runner applies `ADMIT_CEILING_MB` in its own scope): the need grows and the build starts again; or `none` |
| `ram-target` | `yes` when the build directory is on a RAM disk (Windows R:): what the build writes there is the disk driver's memory, out of the job's ceiling, so the door holds it BESIDE the ceiling (twice the biggest growth measured, 2048 MB before any measure); `no` for a real disk or a tmpfs (Linux charges tmpfs writes to the job). A machine key |
| `priority` | The build's rank at the memory door (admit): 0 background, 1 builds, 2 what the human waits for. A waiting job of higher priority asks the build to give way: it stops ("GAVE WAY") and starts again by itself once that job is done. A machine key, a project may override it |
| `needs` | the door jobs this build needs, by their ledger name, `;` between two (`coquille build zone`), or `none`: the door never asks them to stop for this build, even while it waits (admit `Request::needs`). A project key; every machine file writes `none` |
| `park` | folder on a disk that survives the build drive (an SSD) where every evicted build directory is parked as `<park>/<name>` and restored from when it is empty again, or `none` (evicted = rebuilt) |
| `park-max-mb` | ceiling of the whole park in MB: the projects parked longest ago leave first; above 0 when `park` is set, `0` with `park none` |
| `linux` | how this machine runs a Linux command: `none` (directly) or a prefix (`wsl -d archlinux -u root --`); `{linux}` in any value is replaced by it |

`runner` is for a build that runs elsewhere (a WSL distribution, a container) while the floors that
matter are this machine's: forge keeps the place, floors, budget and eviction here. Every child sees
`FORGE_LOCK_HELD=<place>` and `CARGO_BUILD_JOBS=<jobs>` (carried across WSL by `WSLENV` on Windows): a
wrapper must not take a place again, or it waits for itself. `forge --hold-lock` believes that claim only
while that place is really held, so a stale variable never lets an extra build through.
A runner that sees what forge cannot (a WSL rustc, a tmpfs target) writes `process-peak-mb <MB>` and
`ram-disk-mb <MB>` lines to the file named by `FORGE_REPORT` (CONTRACT F11b): one job's cost, and a RAM disk
counted inside its own ceiling that is reserved once per build, never per job. `rebuilt-units <N>` says how many units
its cargo recompiled: 0 lets the next build with nothing to do ask what it really takes (CONTRACT F23).

A build dies with forge, however forge dies (Ctrl-C, `timeout`, `kill -9`): on Unix a guard (`forge --guard`,
started by forge, never by hand) leads the build's process group and kills it when its pipe from forge
closes; on Windows forge sits in a job object the kernel closes with it. No orphan build keeps running.

## A plain `cargo` under the same lock (Linux, WSL)
`sudo sh tools/cargo-lock.sh` wraps the distribution's `/usr/bin/cargo`: every cargo (an agent, an editor, a
script) takes a build place through `forge --hold-lock` (`forge.exe` first under WSL: the Windows places,
shared with every build of the PC), and holds it until the last process of the build is gone, killed
included. Its need is unknown to forge, so it runs ALONE: it waits for the builds running, and the others
wait for it. No forge = refused with 4, never run outside the arbiter. A pacman hook reinstalls it after a rust
upgrade. Its jobs are the arbiter's (`HELD <jobs>`: what the memory left allows), never a fixed number. `sudo sh tools/cargo-lock-test.sh <user>` proves it on
the machine (held while cargo runs, freed on kill, shared between users); the CI runs both on Linux.

## A plain `cargo` refused (Windows, macOS)
`forge --install cargo-through-forge ~/.cargo/bin` puts a door in your cargo config: a cargo started by anything but
forge stops at its first crate and says what to run instead. Builds by forge pay nothing for it. To take it out, delete
the `rustc-wrapper` line it wrote. Not for Linux with the lock above, which gives a plain `cargo` its place instead.

## Memory: as many builds at once as the machine holds, never more
- ONE arbiter per machine: under the `lock` (held a few ms), forge reads the memory left (Windows: the
  smaller of RAM available and commit left; Unix: RAM available) and the builds running, each holding a
  kernel lock ("place", one per core) with a note of what it reserved. Room = memory left minus
  admit's `floor-mb` minus what the others reserved and have not taken yet. A place is released when its build
  ends or dies; a waiting build sleeps on the oldest running place: the kernel wakes it, never a timer.
- A project's need is MEASURED on each machine by its last lone build (`forge --status`): one job's
  biggest process (Windows: the job object's PeakProcessMemoryUsed; Unix: getrusage of the children) and
  the whole build's peak (Windows: PeakJobMemoryUsed; else RAM sampled each second), kept where a reboot
  does not empty it (Unix /var/tmp, Windows the temp folder). It reserves the
  smaller of jobs x one job and its whole peak; its whole peak fits = every core, otherwise as many jobs
  as fit (`CARGO_BUILD_JOBS`). Never measured = it runs alone, on 1 GB a job (its first build is its
  measure; every core on a 2 GB machine froze it before the first watch turn, 06/12/2026). Measured
  06/12/2026 on the PC: 4 projects at once, 12 jobs each, nobody waited.
- Builds run at the LOWEST priority (`nice -n 19`; Windows BELOW_NORMAL): the human's programs come first.
- Memory pressure (memory left under admit's `floor-mb`, or Linux PSI "full avg10" above 1 %): the YOUNGEST
  build gives way (its tree stopped, it starts again once admitted; cargo keeps what it compiled), the
  older ones keep their work. Alone, it halves its jobs; alone with one job it is cut (7) only where the
  OS's own killer acts: full avg10 at 60 % held 30 s (systemd-oomd's defaults), or, where the kernel reports
  no stall (Windows, macOS), memory left under admit's `floor-mb`. On Linux the reserve alone never cuts (a 2 GB
  VM threw away 234 s at 217 MB left, no stall): the build is the kernel's first victim instead
  (`oom_score_adj` 1000), never the human's programs. A milder stall keeps going. Measured 06/12/2026:
  a 2.5 GB eater started beside a build made it give way within 1.2 s, then it finished (code 0).
- Floors are checked before cargo starts and every second while it runs. Under a floor forge first gives
  room back by evicting IDLE projects' build directories, least recently built first (the `.forge-last`
  stamp), never its own, never `tmp`, never one a running build holds (each build keeps
  `.forge-building` locked in its build directory; an evictor that cannot lock it deletes nothing, and any
  other evictor of the machine must follow the same rule); a turn that evicted something never cuts. Then it runs `make-room`,
  measuring after each command; the first turn that made room never cuts (memory given back arrives in
  the next seconds). Only when nothing is left to give does it refuse (before start, 4) or stop ITS OWN
  cargo tree (7).
- Eviction is on demand, never by a clock: an idle project costs nothing until someone needs the room.
- The library cache is restored only into an empty build directory and rewritten only when its
  fingerprint (Cargo.lock, every manifest, `.cargo/config.toml`, `rustc -vV`, RUSTFLAGS) changes, without
  `incremental`: the SSD receives a write only when dependencies change.
- The park (`park`) keeps every build directory an eviction removes, under its lock, before deleting it:
  only files absent from the park or different in size or time are written (a file already there is never
  written again), `incremental`, `tmp` and forge's marks never; a build that finds its directory empty
  starts from its parked copy (times kept, so cargo rebuilds only what changed since). A park that fails never
  blocks an eviction: it is said, and the project rebuilds.

## Layout
- `crates/forge-config`: the two-layer settings (pure).
- `crates/forge-decide`: floors, admission, pressure, who gives way, eviction order, fingerprint, what the
  cache leaves out, exit codes (pure).
- `crates/forge-os`: the ONLY OS knowledge (lock, places, need files, peaks, memory, PSI and disk counters,
  priority, process group, tree copy).
- `crates/forge`: the binary, which only assembles; `tests/door.rs` drives the real binary.
- `crates/stack-plan` (pure) and `crates/stack`: the installer and checker of the project stack.

## Install
    cargo install --git https://github.com/zenonlab/forge forge stack
    cargo install --git https://github.com/zenonlab/assay assay      (the gates `stack` runs)
Then write `forge-machine.conf` beside the forge executable (keys below) for this machine.

## stack: what every Rust project carries
    stack install --public | --private [--build-own "<reason>"]   once, in a new Rust project
    stack check                                                   red while a piece is missing (a public project: README, LICENSE, SECURITY.md too)
    stack bump <crate>                                            moves a git pin to its published HEAD
    stack release <message file> [--plan] <folder>...              publishes, then carries every project pinning it
    stack flaws [--into <file>] [<folder>...]                     known flaws of the third-party libraries
    stack fleet [--hook] [--exceptions <file>] [--flaws <file>] <folder>...   every Rust repository under the folders
`stack.conf` (closed keys) declares visibility, the shared gates (`assay gates`) run before every commit,
the commit language and the build (forge, or a declared own script). `gates all`, or `gates all except a,b
# reason`: a project names what it SKIPS, never what it carries, so a gate added to assay applies to every
project at once; the gate list is `assay gates --list`, never copied here. A public project carries every
gate and English commits; a private one writes the reason of the gates it skips. The install is
idempotent: it merges one line into `.githooks/pre-commit` and `commit-msg`, sets `core.hooksPath` and
keeps the hooks LF (`.gitattributes`).
It also optimises every third-party library in development (`[profile.dev.package."*"]` `opt-level = 3`, added to
the root manifest, an existing `opt-level` never overwritten): our crates stay a fast debug build, a test that runs a
library (rendering, parsing) is several times faster. `stack check` is red without it; the one exception is
`opt-level = 0 # libraries-debug: <reason>`, to debug inside a library.
A git dependency pinned to a full commit (`rev = "<40 hex>"`) whose `Cargo.lock` builds another commit (the one
after `#`) is red for `stack check` and refused by the pre-commit hook: a `rev` moved by hand builds the old code.
`stack bump <crate>` is the one way to move such a pin: it reads the published HEAD (`git ls-remote`), rewrites
that one `rev`, runs `cargo update -p <crate>`, checks the lock builds it, and puts the manifest back on failure.
Linux binaries from a Windows machine: `forge --linux build --release -q` (cargo in the Linux of `linux`, target in
memory), then `forge --linux --install stack //usr/local/bin` (two slashes: Git Bash rewrites a path with one).
`stack fleet` runs `stack check` on every git repository tracking a Cargo.toml directly under the folders,
all at once: red on a gap, on an exception for a complete or missing repository, and when it found none.
`stack flaws` asks `cargo-deny` (`cargo install --locked cargo-deny`) for the known flaws of every tracked `Cargo.lock`;
an accepted one is a line of the project's `deny.toml` with its reason. `stack publish` refuses on one. With
`--flaws <file>` the fleet reads the last look kept in that file and starts the next one apart, once a day.
`stack copies <place> <folder>...` keeps a second copy, under `<place>` (another disk), of every repository holding commits
no remote has; `--copies <file> <place>` has the fleet do it once a day. Get one back: `git clone <place>/<name>.git`.
Exceptions: `<repository folder> protection <reason>` per line. `--hook` prints to stdout and exits 0,
for a session-start hook whose harness reads stdout only then.

`stack release <message file> <folder>...`, run in the project to release, plays the whole chain: that project, then
every project under the folders that pins it, each after all it pins: pin and lock moved and committed, tests proven,
mutants played, published, release-built and installed (only the programs already installed beside `stack`). Facts are
measured again after every step, so a release cut anywhere is resumed by the same command. A project holding work of
its own names its message with `--for <project>=<message file>`; `--plan` says the first step each owes and does
nothing. Each repository names the variable holding its token: `git config stack.publishTokenVar <VARIABLE>`.

Zero third-party crates; one dependency of ours, `admit` (zenonlab/admit, std only), the memory door every
build goes through: started only if the machine holds its ceiling, then held under it by the kernel.
`forge.conf` here makes forge build itself. Contract: `CONTRACT.md`.
Work list: `BACKLOG.md`.
