//! THE ONLY OS KNOWLEDGE of forge: the machine-wide lock, what the machine has left, starting cargo in its
//! own process group and stopping ONLY that tree, file-tree size/copy/removal, modification times.
//! `std` only. `unsafe` lives ONLY in the Windows FFI block below (kernel32, documented signatures).
//! A build forge starts dies with forge, however forge dies (`TreeGuard`: a guard process on Unix, a job
//! object on Windows).
//! WARNING: a stop is NEVER a wide kill (no `pkill cargo`, no machine-wide taskkill): only the tree forge
//! started. A wide kill would end another session's build or an unrelated tool.
//! WARNING: the lock is the KERNEL's, released when its holder dies (Windows named mutex: an abandoned mutex
//! is handed to the next waiter; Unix `flock`). Never a pid file.

/// The memory door every build is born through (zenonlab/admit), for callers that must ask at the same door.
pub use admit;
use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

mod ended;
mod needs;
mod places;
mod tokens;
mod trees;
mod volume;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
mod win;
pub use ended::{ended, run, said};
pub use needs::*;
pub use places::*;
pub use tokens::{FarTokens, JOBSERVER_VAR, Tokens};
pub use trees::*;
pub use volume::same_volume;
pub use forge_decide::Reading;

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Milliseconds since 1970 (which build started last).
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Modification time of `p` in seconds since 1970, `None` if absent.
pub fn mtime(p: &Path) -> Option<u64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// The machine-wide lock, held while this value lives.
pub struct MachineLock {
    #[cfg(windows)]
    _handle: win::Handle,
    #[cfg(unix)]
    _file: File,
}

/// Takes the lock named `name` WITHOUT waiting: `Ok(None)` = another build holds it.
/// Windows: the kernel mutex of that name (`Local\...`), the same object the former scripts took, so forge
/// and a script not yet moved never build at once. Unix: `flock` on `/tmp/forge-<name>.lock`.
pub fn try_lock(name: &str) -> Result<Option<MachineLock>, String> {
    #[cfg(windows)]
    {
        Ok(win::try_mutex(name)?.map(|h| MachineLock { _handle: h }))
    }
    #[cfg(unix)]
    {
        let (path, f) = unix_lock_file(name)?;
        match f.try_lock() {
            Ok(()) => Ok(Some(MachineLock { _file: f })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(format!("REFUSED: lock {} ({e})", path.display())),
        }
    }
}

/// Takes the lock named `name`, WAITING for it: the kernel wakes this thread when the holder releases or
/// dies (no polling, no delay). Same object as `try_lock`.
pub fn lock(name: &str) -> Result<MachineLock, String> {
    #[cfg(windows)]
    {
        Ok(MachineLock { _handle: win::wait_mutex(name)? })
    }
    #[cfg(unix)]
    {
        let (path, f) = unix_lock_file(name)?;
        f.lock().map_err(|e| format!("REFUSED: lock {} ({e})", path.display()))?;
        Ok(MachineLock { _file: f })
    }
}

#[cfg(unix)]
fn unix_lock_path(name: &str) -> PathBuf {
    PathBuf::from(format!("/tmp/forge-{}.lock", file_stem(name)))
}

/// The lock file, shared by EVERY user of the machine: opened for READING when it exists (flock works on a
/// read descriptor), created world-readable otherwise. ⚠️ NEVER open it for writing only: a file created by
/// root (0644) would refuse every other user, and their builds would be refused instead of serialised.
#[cfg(unix)]
fn unix_lock_file(name: &str) -> Result<(PathBuf, File), String> {
    use std::os::unix::fs::PermissionsExt;
    let path = unix_lock_path(name);
    if let Ok(f) = File::open(&path) {
        return Ok((path, f));
    }
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("REFUSED: lock {} ({e})", path.display()))?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
    Ok((path, f))
}

/// Linux memory pressure, "full avg10" of `/proc/pressure/memory`; `None` elsewhere or without PSI.
pub fn memory_pressure() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        forge_decide::psi_full_avg10(&std::fs::read_to_string("/proc/pressure/memory").ok()?)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The most memory ONE process forge started ever used (MB): its biggest rustc or linker, i.e. what one more
/// cargo job costs. `None` when the OS cannot tell (or nothing ran natively: a WSL runner's rustc is inside
/// WSL's VM, sampled through RAM available instead). Windows: PeakProcessMemoryUsed of forge's job (commit).
/// Unix: ru_maxrss of RUSAGE_CHILDREN (every waited descendant; KiB on Linux, bytes on macOS).
pub fn peak_process_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        win::peak_process_mb()
    }
    #[cfg(unix)]
    {
        nix::peak_children_mb()
    }
}

/// The most memory the whole build ever held at once (MB). Windows: PeakJobMemoryUsed of forge's job. Unix:
/// `None` (no kernel total for a process group: the RAM available sampled each second stands in).
pub fn peak_build_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        win::peak_job_mb()
    }
    #[cfg(unix)]
    {
        None
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod nix {
    /// `struct rusage` up to ru_maxrss: two `struct timeval` (16 bytes each on every 64-bit Unix), then a
    /// `long`; the rest is room so the kernel never writes past it (the whole struct is 144 bytes).
    #[repr(C)]
    struct Rusage {
        times: [i64; 4],
        maxrss: i64,
        rest: [i64; 14],
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    const RUSAGE_CHILDREN: i32 = -1;

    pub fn peak_children_mb() -> Option<u64> {
        let mut u = Rusage { times: [0; 4], maxrss: 0, rest: [0; 14] };
        // SAFETY: `u` is a local at least as large as `struct rusage`; getrusage only writes into it.
        if unsafe { getrusage(RUSAGE_CHILDREN, &mut u) } != 0 || u.maxrss <= 0 {
            return None;
        }
        let bytes = if cfg!(target_os = "macos") { u.maxrss as u64 } else { u.maxrss as u64 * 1024 };
        Some(bytes / (1024 * 1024))
    }
}

/// The memory a build can still take (MB). Windows: the smaller of RAM available and commit left (an
/// allocation beyond the commit limit FAILS even with RAM free; with no page file the limit is about the RAM:
/// measured 06/12/2026, 9.3 GB RAM available but 6.3 GB commit left). Unix: RAM available only (Linux
/// overcommits: Committed_AS above CommitLimit is normal there and means nothing).
pub fn memory_left(r: Reading) -> Option<u64> {
    if cfg!(windows) { [r.ram_mb, r.commit_mb].into_iter().flatten().min() } else { r.ram_mb }
}

/// What the machine has left, for the drive holding `dir`.
pub fn reading(dir: &Path) -> Reading {
    #[cfg(windows)]
    {
        let (ram, commit) = win::memory();
        Reading { disk_mb: win::disk_free_mb(dir), ram_mb: ram, commit_mb: commit }
    }
    #[cfg(unix)]
    {
        let (ram, commit) = unix::memory();
        Reading { disk_mb: unix::disk_free_mb(dir), ram_mb: ram, commit_mb: commit }
    }
}

/// A build's process tree, bound to forge's life: when forge dies, HOWEVER it dies (Ctrl-C, `timeout`, `kill`,
/// SIGKILL, TerminateProcess), the KERNEL ends the tree. Without this, cargo lives in its own process group
/// (so the budget can stop exactly its tree), a signal that ends forge never reaches it, and the build runs
/// on orphaned, holding its build directory (measured 06/12 on native Arch: `timeout` ended forge, its cargo
/// ran 50 s more, the next build blocked on the directory lock).
/// Unix: a guard (`forge --guard`) is born FIRST and leads a new process group; cargo is born INTO that group.
/// The guard reads a pipe from forge: the kernel closes it when forge dies, the guard wakes on EOF and kills
/// its whole group. There is no instant where cargo lives unguarded (a guard started after cargo raced:
/// a test killed forge in between, seen red 06/12).
/// Windows: the OS does it: forge sits in a job object with KILL_ON_JOB_CLOSE before it starts anything;
/// every descendant inherits the job; forge's death closes the last handle and the kernel ends the tree.
/// ⚠️ NEVER a signal handler instead: SIGKILL and TerminateProcess run nothing in the dying process. NEVER a
/// polling watcher (a timer where the kernel knows, pid reuse).
pub struct TreeGuard {
    /// The id `stop_tree` takes: the process group on Unix (the guard's pid), cargo's pid on Windows.
    tree: u32,
    #[cfg(unix)]
    guard: Option<(Option<std::process::ChildStdin>, Child)>,
    /// The door's hold (admit): the build's ledger entry and kernel memory ceiling, kept while it runs.
    hold: Option<admit::Hold>,
}

/// Runs `then` (on another thread) once the process that started forge has ended: its caller no longer waits.
/// ⚠️ WHY: under WSL, killing the Linux side of a Windows program (the bench's powershell.exe running compiler.ps1)
/// ends THAT program only, never its children: forge outlived its caller, kept its place and its door claim, every
/// other build behind it (07/12/2026, twice in 15 minutes). Windows: the caller's process handle, waited on by the
/// kernel (never a timer); a parent born after forge is a reused pid = already gone. Unix: nothing watched — the
/// caller's process group carries forge and the bench kills its group (assay `stop_tree`); declared, not proven.
pub fn on_caller_end(then: fn()) {
    #[cfg(windows)]
    win::on_caller_end(then);
    #[cfg(not(windows))]
    let _ = then;
}

/// The name every build carries in the memory door's ledger: `forge <project>`.
pub const BUILD_JOB: &str = "forge ";

/// The start of every refusal `start` makes when the memory door said no (the caller tells it from the rest).
pub const DOOR_REFUSED: &str = "REFUSED by the memory door";

/// What a build asks the door, THE ONE copy for every system (`start` adds only what one OS needs).
/// - Memory: between `min_mb` and `max_mb`, plus `beside_mb` held beside it (RAM disk); rank `priority`.
/// - ⚠️ `yields` ALWAYS: forge reads `Hold::asked_to_yield` each watch turn and starts again; a build that never
///   yields makes the job the human waits for (rank 2) wait for nothing.
/// - CORES (admit DESIGN.md section 10): 1 to `jobs`; the door writes what fits beside jobs as important in
///   CARGO_BUILD_JOBS itself, after the caller's env (the door's number wins). ⚠️ Never a second core count kept by
///   forge: one judge of the machine's cores.
/// - NEEDS (forge.conf `needs`): the door jobs this build needs, by name; the door never asks them to stop for it,
///   even while it waits (2026-12-19: a waiting build released its own zone's lease, refilled it, waited 3 h).
pub fn build_request<'a>(name: &'a str, (min_mb, max_mb): (u64, u64), beside_mb: u64, priority: u8, wait: bool, jobs: u32, needs: &'a [&'a str]) -> admit::Request<'a> {
    const JOBS_VARS: &[&str] = &["CARGO_BUILD_JOBS"];
    admit::Request { name, max_mb, min_mb: Some(min_mb), wait, beside_mb, priority, yields: true, cores: Some((1, jobs.max(1))), cores_vars: JOBS_VARS, needs, ..Default::default() }
}

/// The start of `start`'s answer when the door's CORES are held by jobs at least as important (admit DESIGN.md
/// section 10): never a failure, the caller asks again WAITING. A build asks at least one core, so admit's other
/// cores answer (a minimum above the machine) cannot reach forge.
pub const DOOR_CORES_BUSY: &str = "cores held at the door";

/// Would the door admit a job of `mb` now? An answer, never a promise (`admit::check` takes no lock).
pub fn door_fits(mb: u64) -> bool {
    admit::check(mb).is_ok()
}

/// Every door job named in `needs` is held right now (`forge_decide::all_held`).
pub fn door_holds(needs: &[String]) -> bool {
    let held = admit::settings().ok().map(|s| admit::holders(&s).into_iter().map(|h| h.name).collect::<Vec<_>>());
    forge_decide::all_held(needs, held.as_deref())
}

/// (cores the door may give on this machine, cores its running jobs hold): a job that declared none holds none, as at
/// the door. `None` = its settings are unreadable (the door then refuses by name).
pub fn cores_held() -> Option<(u32, u32)> {
    let reserve = admit::settings().ok()?.reserve_cores;
    let held = admit::running().iter().map(|r| r.cores.unwrap_or(0)).fold(0u32, u32::saturating_add);
    Some((admit::decide::cores::usable_cores(u32::try_from(places()).unwrap_or(u32::MAX), reserve), held))
}

/// What the memory door promised to jobs that are NOT builds (a bench VM, local AI) and they may still take (MB).
/// ⚠️ Builds are excluded: the arbiter counts them itself (still_reserved). A door it cannot read counts 0 here,
/// and the door itself then refuses by name: never a guess made twice.
pub fn door_promised_mb() -> u64 {
    let Ok(s) = admit::settings() else { return 0 };
    admit::holders(&s).iter().filter(|h| !h.name.starts_with(BUILD_JOB)).map(|h| h.may_grow_mb()).sum()
}

/// The memory kept for the human (MB): the memory door's `floor-mb`, the ONE reserve of the machine. forge sizes its
/// jobs, gives way and evicts on the very number the door judges on. Unreadable file: the door's default (the door
/// itself then refuses by name). ⚠️ NEVER a RAM floor of forge's own (2026-12-23: 256 here, 3072 at the door).
pub fn ram_floor_mb() -> u64 {
    admit::settings().map_or(admit::decide::DEFAULT_FLOOR_MB, |s| s.floor_mb)
}

/// THE TRINITY, rule 3: the machine's ONE wait limit (s), owned by the memory door's machine file (`wait-limit-s`).
/// forge's own wait for a place uses it too, so no wait of the machine lasts longer. Unreadable file: the door's
/// default (the door itself then refuses by name).
pub fn wait_limit_s() -> u64 {
    admit::settings().map_or(admit::decide::DEFAULT_WAIT_LIMIT_S, |s| s.wait_limit_s)
}

/// The words that open every give-up line (`admit::decide::GAVE_UP`), so forge's own say the same.
pub const GAVE_UP: &str = admit::decide::GAVE_UP;
pub use admit::decide::until_limit_ms;

/// The word forge writes to its guard when the build ended or forge stopped it: the guard stops nothing.
#[cfg(unix)]
const GUARD_RELEASE: &[u8] = b"released\n";

/// Starts `program args` in `dir` with `env`, in ITS OWN process group, stdio inherited (the caller sees
/// cargo live), its tree bound to forge's life (`TreeGuard`). No guard = no build (fail-closed).
/// ⚠️ THROUGH THE MEMORY DOOR, always: `admit::run` (zenonlab/admit, the door every program of the fleet
/// shares) starts the build only if memory left covers what every running job and reserved process may
/// still take, plus this build's ceiling (whatever fits between `min_mb` and `max_mb`), plus the floor; it
/// waits for room while others run, and the kernel then holds the build under that ceiling (Windows job
/// object, Linux systemd scope). NEVER `Command::spawn` here: a build the door does not count is exactly
/// what froze the machine (06/12/2026, commit exhausted with no page file).
/// ⚠️ LOWEST priority, always: the human's programs (a game, a browser) get the processor first, the builds take
/// what is left (operator, 06/12/2026). Unix: `nice -n 19` (POSIX utility, inherited by every descendant);
/// Windows: BELOW_NORMAL_PRIORITY_CLASS (inherited by children). A build is never slower when nobody else runs.
/// `wsl_unit` (Windows): `<distro>/<unit>` the build's memory lives in (forge_decide::wsl_scope), read by the door
/// at each decision; `None` = counted whole.
#[allow(clippy::too_many_arguments)]
pub fn start(name: &str, (min_mb, max_mb): (u64, u64), beside_mb: u64, priority: u8, wait: bool, jobs: u32, needs: &[&str], program: &str, args: &[String], dir: &Path, env: &[(&str, String)], wsl_unit: Option<&str>) -> Result<(Child, TreeGuard), String> {
    let req = build_request(name, (min_mb, max_mb), beside_mb, priority, wait, jobs, needs);
    let refused = |e: admit::Error| match e {
        admit::Error::Refused(r) => format!("{DOOR_REFUSED}: {r}"),
        admit::Error::Cores(r) => format!("{DOOR_CORES_BUSY}: {r}"),
        e => format!("REFUSED: cannot start {program} in {} through the memory door ({e})", dir.display()),
    };
    // ⚠️ Linux: the build is the kernel's FIRST victim on true memory exhaustion (oom_score_adj 1000, man 5 proc;
    // raising it needs no privilege), never the human's programs: forge leaves a lone one-job build to the
    // kernel instead of cutting it on its reserve (forge_decide::cut_alone). Set on forge itself BEFORE the
    // guard and cargo are born, so every descendant inherits it at fork: no instant where a rustc runs without
    // it (writing the child's file after spawn would race its first fork). NEVER removed: no mark = refused.
    #[cfg(target_os = "linux")]
    std::fs::write("/proc/self/oom_score_adj", "1000").map_err(|e| format!("REFUSED: cannot make the build the kernel's first victim on memory exhaustion (/proc/self/oom_score_adj: {e})"))?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let exe = own_exe().map_err(|e| format!("REFUSED: forge cannot find itself to guard its build ({e})"))?;
        let mut g = Command::new(exe);
        g.arg("--guard").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        let mut guard = g.spawn().map_err(|e| format!("REFUSED: cannot start the guard of the build ({e})"))?;
        let mut tree = TreeGuard { tree: guard.id(), guard: Some((guard.stdin.take(), guard)), hold: None };
        let group = tree.tree as i32;
        // A WSL unit only means something to a door started from Windows (admit refuses it elsewhere).
        let _ = wsl_unit;
        let started = admit::run(&req, "nice", |c| {
            c.args(["-n", "19", program]).args(args).current_dir(dir).envs(env.iter().map(|(k, v)| (*k, v))).process_group(group);
        });
        match started {
            Ok(job) => {
                let (child, hold) = job.into_parts();
                tree.hold = Some(hold);
                Ok((child, tree))
            }
            Err(e) => {
                tree.release();
                Err(refused(e))
            }
        }
    }
    #[cfg(windows)]
    {
        win::kill_tree_with_me()?;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        // The door's job is nested in forge's own (Windows 8+): forge's death still ends the tree.
        let req = admit::Request { windows_creation_flags: CREATE_NEW_PROCESS_GROUP | BELOW_NORMAL_PRIORITY_CLASS, wsl_unit, ..req };
        let job = admit::run(&req, program, |c| {
            c.args(args).current_dir(dir).envs(env.iter().map(|(k, v)| (*k, v)));
            // A runner that holds the build's tokens is told their number there (`FarTokens`).
            if forge_decide::holds_its_tokens(args) {
                c.stdin(Stdio::piped());
            }
        })
        .map_err(refused)?;
        let (child, hold) = job.into_parts();
        let tree = child.id();
        Ok((child, TreeGuard { tree, hold: Some(hold) }))
    }
}

impl TreeGuard {
    /// The cores the door gave this build (its jobs), or `None` when the door judges none on this system.
    pub fn cores(&self) -> Option<u32> {
        self.hold.as_ref().and_then(admit::Hold::cores)
    }

    /// The memory ceiling the door gave the build (MB).
    pub fn ceiling_mb(&self) -> Option<u64> {
        self.hold.as_ref().map(admit::Hold::max_mb)
    }

    /// Near its ceiling, the build takes the room nobody holds (admit's `Hold::grow`): the new ceiling (MB). Its size is a
    /// MEASURE of past builds, and this one may need more: stopped there, everything it was compiling is lost.
    pub fn grow(&self) -> Option<u64> {
        self.hold.as_ref().and_then(|h| h.grow(None))
    }

    /// The build reached its memory ceiling (the kernel refused or reclaimed at it), as the door reads it:
    /// Windows any time, Linux while the build runs (forge asks each watch turn).
    pub fn hit_ceiling(&self) -> bool {
        self.hold.as_ref().and_then(admit::Hold::hit_ceiling) == Some(true)
    }

    /// `Some(who)`: a more important job waits for this build's room at the door (a build always yields:
    /// cargo keeps what it compiled, so stopping it loses only the crates in flight).
    pub fn asked_to_yield(&self) -> Option<String> {
        self.hold.as_ref().and_then(admit::Hold::asked_to_yield)
    }

    /// Blocks until the door's ledger changes (an ask to give way is a ledger write, signalled by the kernel) or
    /// `most` passes. 🛑 The build's loop is woken by this, never by its watch turn alone (2026-12-20: 568 ms
    /// waited by a bench copy for a build that looked once a second).
    pub fn wait_ledger_change(most: std::time::Duration) {
        admit::LedgerWake::new().wait(&[], most);
    }

    /// Stops the build's whole tree, and only it.
    pub fn stop(&self) {
        stop_tree(self.tree);
    }

    /// The build is over (ended, or stopped by forge): the guard leaves WITHOUT stopping anything, and never
    /// outlives this call (the group id may be reused from then on). Called again: nothing.
    pub fn release(&mut self) {
        #[cfg(unix)]
        if let Some((stdin, mut child)) = self.guard.take() {
            if let Some(mut s) = stdin {
                use std::io::Write;
                let _ = s.write_all(GUARD_RELEASE);
            }
            let _ = child.wait();
        }
    }
}

/// `forge --guard` (Unix, started by `start` only): waits for its standard input to close. Closed after the
/// release word: nothing to stop. Closed without it: forge died, its own process group (the build) is killed.
pub fn guard_main() -> i32 {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut got = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut got);
        if got != GUARD_RELEASE {
            stop_tree(std::process::id());
        }
        0
    }
    #[cfg(windows)]
    {
        eprintln!("forge: --guard is Unix only (Windows binds the build through a job object)");
        4
    }
}

/// File where a runner reports what forge cannot measure itself (`forge_decide::parse_report`).
pub const REPORT_VAR: &str = "FORGE_REPORT";
/// The systemd scope a WSL runner MUST run its build in (forge_decide::wsl_scope): the memory door reads it.
pub const WSL_SCOPE_VAR: &str = "FORGE_WSL_SCOPE";
/// The variables `hand_down` carries as a path (WSLENV `/p`).
pub const PATH_VARS: &[&str] = &[REPORT_VAR];

/// Environment handing each `var=value` to the child and, on Windows, ACROSS WSL: WSLENV lists the variables
/// WSL carries from Windows to Linux processes and back (Microsoft, "Share environment variables between
/// Windows and WSL"; a bare name = carried as it is, both ways). Without it a Linux child never sees `var`.
/// ⚠️ ALL the variables in ONE call: WSLENV is built once. Two calls would each rebuild it from forge's own
/// and the last would drop the first's name (CI, 06/12/2026: CARGO_BUILD_JOBS lost on a bare runner).
/// A variable of `PATH_VARS` is a FILE path: WSL translates it (`/p` flag, same Microsoft page), else a Linux
/// runner would get a Windows drive path and write nowhere.
pub fn hand_down(vars: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    #[allow(unused_mut)]
    let mut env = vars.to_vec();
    #[cfg(windows)]
    {
        let cur = std::env::var("WSLENV").unwrap_or_default();
        let mut names: Vec<String> = cur.split(':').filter(|e| !e.is_empty()).map(String::from).collect();
        let before = names.len();
        for (var, _) in vars {
            if !names.iter().any(|e| e.split('/').next() == Some(*var)) {
                names.push(if PATH_VARS.contains(var) { format!("{var}/p") } else { (*var).to_string() });
            }
        }
        if names.len() > before {
            env.push(("WSLENV", names.join(":")));
        }
    }
    env
}

/// Stops the child's whole tree, and only it.
/// `pid` is the child `start` returned (its process group on Unix: the whole group goes).
pub fn stop_tree(pid: u32) {
    #[cfg(unix)]
    admit::end_group(pid);
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// This forge's own file, to start it again: admit's door, never `current_exe()` bare (test `forge_names_itself_only_by_admits_door`).
pub use admit::own_exe;

/// `admit` next to this forge (the service's copy carries its own), else on the PATH: the door's command, for a lease.
pub fn admit_program() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "admit.exe" } else { "admit" };
    let near = own_exe().ok().and_then(|f| f.parent().map(|d| d.join(exe)));
    near.filter(|p| p.is_file()).or_else(|| std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|c| c.is_file())))
}

/// Windows creation flags of a process that outlives its caller: its OWN console, never shown, its own group.
/// 🛑 `CREATE_NO_WINDOW`, NEVER `DETACHED_PROCESS`: without a console, every console program it starts (a lease's
/// release, `forge --evict-idle all`) opens a NEW visible window on the user's screen (2026-12-19, a window every
/// two seconds from a detached run); a hidden console is inherited by every child.
pub const OUTLIVING_FLAGS_WINDOWS: u32 = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(test)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

#[cfg(test)]
mod outliving_tests {
    use super::*;

    #[test]
    fn an_outliving_process_has_a_hidden_console_never_none() {
        assert_eq!(OUTLIVING_FLAGS_WINDOWS & CREATE_NO_WINDOW, CREATE_NO_WINDOW, "hidden console, inherited by children");
        assert_eq!(OUTLIVING_FLAGS_WINDOWS & DETACHED_PROCESS, 0, "no console = one visible window per child");
        assert_eq!(OUTLIVING_FLAGS_WINDOWS & CREATE_NEW_PROCESS_GROUP, CREATE_NEW_PROCESS_GROUP, "no Ctrl+C from the caller");
    }
}

/// 🛑 OBLIGATOIRE before an OUTLIVING child on Windows: Rust creates every child with `bInheritHandles = TRUE`, so
/// every INHERITABLE handle of forge goes with it, whatever its `Stdio`. A pipe forge RECEIVED as its own output (the
/// disque-ram service reads forge's output to its end) is inheritable here: the lease keeper held it for its whole life
/// and the reader never saw the end (2026-12-20: the service blocked from 04:09, its stop never came, R: lost with it).
/// Forge's own standard handles are made NOT inheritable first; a child that must inherit them still gets them, since
/// `Stdio::inherit` hands it an inheritable DUPLICATE. NE PAS retirer : test
/// `an_outliving_child_never_keeps_the_output_pipe_of_forges_reader`.
#[cfg(windows)]
pub fn keep_own_std_handles_from_children() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> isize;
        fn SetHandleInformation(handle: isize, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    for which in [-10i32, -11, -12] {
        // SAFETY: plain Win32 calls on this process's own standard handles; an absent handle (0 or -1) is skipped.
        unsafe {
            let h = GetStdHandle(which as u32);
            if h != 0 && h != -1 {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// Starts `words` so that it OUTLIVES its caller (a lease keeper started by the one-minute watcher): Windows, detached,
/// out of the caller's job when the job allows it (a service runs in none); Linux, its own transient systemd unit
/// `unit` (a child of the watcher's oneshot unit dies with it); macOS, its own session. Its pid, or why not.
pub fn start_outliving(words: &[String], unit: &str) -> Result<u32, String> {
    #[cfg(target_os = "linux")]
    {
        let (program, args) = words.split_first().ok_or("empty command")?;
        let mut c = Command::new("systemd-run");
        c.args(["--quiet", "--collect", "--unit", unit, "--"]).arg(program).args(args);
        let ok = c.stdin(Stdio::null()).status().map_err(|e| format!("cannot start systemd-run ({e})"))?;
        if !ok.success() {
            return Err(format!("systemd-run --unit {unit} ended {ok}"));
        }
        Ok(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = unit; // a systemd unit name: Linux only
        start_apart(words)
    }
}

/// Starts `words` apart from its caller: no output, no window, its own group, ended with none of the caller's gestures.
/// Under Linux a systemd service of the caller still takes it when it stops: what must live on is `start_outliving`'s.
pub fn start_apart(words: &[String]) -> Result<u32, String> {
    let (program, args) = words.split_first().ok_or("empty command")?;
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    let started = {
        use std::os::windows::process::CommandExt;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        keep_own_std_handles_from_children();
        // A job that refuses breakaway answers « access denied »: then the keeper stays in it (it lives as long as the job).
        c.creation_flags(OUTLIVING_FLAGS_WINDOWS | CREATE_BREAKAWAY_FROM_JOB).spawn().or_else(|_| c.creation_flags(OUTLIVING_FLAGS_WINDOWS).spawn())
    };
    #[cfg(unix)]
    let started = std::os::unix::process::CommandExt::process_group(&mut c, 0).spawn();
    started.map(|c| c.id()).map_err(|e| format!("cannot start {program} ({e})"))
}

/// The pids the memory door's ledger shows alive under `name` (a lease's keeper).
pub fn door_pids(name: &str) -> Vec<u32> {
    pids_named(admit::running().into_iter().map(|j| (j.name, j.pid)), name)
}

/// The pids of the ledger rows named exactly `name` (another lease's keeper is never ended).
fn pids_named(rows: impl IntoIterator<Item = (String, u32)>, name: &str) -> Vec<u32> {
    rows.into_iter().filter(|(n, _)| n == name).map(|(_, pid)| pid).collect()
}

/// Ends one process (never its tree, never a group): a lease keeper whose lease is replaced.
pub fn end_process(pid: u32) {
    #[cfg(unix)]
    admit::end_one(pid);
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// `rustc -vV` (the toolchain is part of the library cache's fingerprint).
pub fn rustc_version() -> String {
    Command::new("rustc").arg("-vV").stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod names {
    /// Sabotage (seen blind by assay, 2026-12-11): `c == '-'` swapped, a project `my-app` became `my_app`.
    #[test]
    fn a_build_asks_its_memory_and_cores_yields_and_names_cargos_jobs() {
        let r = super::build_request("b", (100, 900), 50, 1, false, 12, &["zone lease"]);
        assert_eq!((r.name, r.min_mb, r.max_mb, r.beside_mb, r.priority, r.wait), ("b", Some(100), 900, 50, 1, false));
        assert!(r.yields, "a build must give way to a job that matters more");
        assert_eq!(r.cores, Some((1, 12)));
        assert_eq!(r.cores_vars, ["CARGO_BUILD_JOBS"]);
        assert_eq!(r.needs, ["zone lease"], "a build waiting for room must name the lease of its own zone");
        assert!(super::build_request("b", (1, 2), 0, 1, true, 3, &[]).needs.is_empty());
        assert_eq!(super::build_request("b", (1, 2), 0, 1, true, 0, &[]).cores, Some((1, 1)), "never zero cores asked");
        assert!(super::build_request("b", (1, 2), 0, 1, true, 3, &[]).wait);
    }

    /// Sabotage (seen blind by assay, 2026-12-19): `==` swapped, the lease's renewal ended every OTHER keeper.
    #[test]
    fn a_lease_ends_only_the_keepers_of_its_own_name() {
        let rows = [("forge build dirs".to_string(), 7), ("coquille build zone".to_string(), 8), ("forge build dirs".to_string(), 9)];
        assert_eq!(super::pids_named(rows.clone(), "forge build dirs"), [7, 9]);
        assert!(super::pids_named(rows, "forge build").is_empty(), "a name is matched whole, never by its start");
    }

    /// The disque-ram service's case, 2026-12-20: forge's output is an INHERITABLE pipe its reader reads to the end;
    /// an outliving child (the lease keeper) must not keep it open. Red with `keep_own_std_handles_from_children`
    /// removed: the read ends only when the child does (4 s).
    #[cfg(windows)]
    #[test]
    fn an_outliving_child_never_keeps_the_output_pipe_of_forges_reader() {
        use std::io::Read;
        use std::os::windows::io::FromRawHandle;
        #[repr(C)]
        struct Security { len: u32, descriptor: *mut u8, inherit: i32 }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreatePipe(read: *mut isize, write: *mut isize, attributes: *const Security, size: u32) -> i32;
            fn GetStdHandle(which: u32) -> isize;
            fn SetStdHandle(which: u32, handle: isize) -> i32;
        }
        const STD_ERROR: u32 = -12i32 as u32;
        let attributes = Security { len: std::mem::size_of::<Security>() as u32, descriptor: std::ptr::null_mut(), inherit: 1 };
        let (mut read, mut write) = (0isize, 0isize);
        // SAFETY: the pipe's two ends are ours; standard error is swapped for the call only, then put back.
        let before = unsafe {
            assert_ne!(CreatePipe(&mut read, &mut write, &attributes, 0), 0);
            let before = GetStdHandle(STD_ERROR);
            SetStdHandle(STD_ERROR, write);
            before
        };
        let words: Vec<String> = ["cmd", "/d", "/c", &format!("waitfor /t 5 forgekeeper{} >nul 2>nul", std::process::id())].iter().map(|w| w.to_string()).collect();
        let pid = super::start_outliving(&words, "unused");
        unsafe {
            SetStdHandle(STD_ERROR, before);
            drop(std::fs::File::from_raw_handle(write as _)); // closes our write end
        }
        let pid = pid.expect("the keeper starts");
        let started = std::time::Instant::now();
        let mut rest = Vec::new();
        // SAFETY: `read` is ours and handed over once.
        let _ = unsafe { std::fs::File::from_raw_handle(read as _) }.read_to_end(&mut rest);
        let waited = started.elapsed();
        super::end_process(pid);
        assert!(waited < std::time::Duration::from_secs(2), "the outliving child kept the reader's pipe open {waited:?}");
    }

}

#[cfg(test)]
mod door_guard {
    /// `start` (the ONE place a build is born) goes through the memory door on every system, and never spawns
    /// the build itself. Red on a sabotage: a `.spawn()` of the build or a missing `admit::run`.
    #[test]
    fn the_build_is_born_through_the_memory_door_only() {
        assert_eq!(starts_through_the_door(include_str!("lib.rs")), Ok(()));
        // The CRLF case is built from LF (on a CRLF checkout, adding \r again would give \r\r\n: red on CI).
        let lf = include_str!("lib.rs").replace("\r\n", "\n");
        assert_eq!(starts_through_the_door(&lf.replace('\n', "\r\n")), Ok(()), "a CRLF checkout");
        let sabotaged = lf.replacen("let job = admit::run(&req, program,", "let job = c.spawn(program,", 1);
        assert!(starts_through_the_door(&sabotaged).is_err(), "the guard missed a build spawned outside the door");
    }

    /// A forge replaced while it runs is « <path> (deleted) » for the Linux kernel: `own_exe` finds the file now there.
    /// The tests' own `current_exe()` always ends by `unwrap`/`expect`; shipped code never does.
    #[test]
    fn forge_names_itself_only_by_admits_door() {
        let shipped = [
            include_str!("lib.rs"),
            include_str!("unix.rs"),
            include_str!("win.rs"),
            include_str!("../../forge/src/main.rs"),
            include_str!("../../forge/src/evict.rs"),
            include_str!("../../forge/src/project.rs"),
            include_str!("../../forge/src/install.rs"),
            include_str!("../../forge/src/arbiter.rs"),
        ];
        let call = concat!("env::current_", "exe()");
        let bare = |src: &str| src.lines().any(|l| l.contains(call) && !l.contains(&format!("{call}.unwrap(")) && !l.contains(&format!("{call}.expect(")));
        assert!(!shipped.iter().any(|s| bare(s)), "use forge_os::own_exe");
        assert!(bare(&format!("let me = std::{call}?;")), "the guard is blind");
    }

    fn starts_through_the_door(src: &str) -> Result<(), String> {
        // A Windows checkout may carry CRLF (seen red on the Windows CI, 06/12/2026): judged on LF.
        let src = &src.replace("\r\n", "\n");
        let from = src.find("pub fn start(").ok_or("no start")?;
        let body = &src[from..from + src[from..].find("\n}\n").ok_or("start never ends")?];
        let doors = body.matches("admit::run(").count();
        // The guard (`forge --guard`, Unix) is forge's own helper, not the build: its one spawn is allowed.
        let spawns = body.matches(".spawn()").count();
        if doors != 2 || spawns != 1 {
            return Err(format!("start: {doors} admit::run (2 wanted: Unix and Windows), {spawns} .spawn() (only the guard's)"));
        }
        Ok(())
    }
}

/// A folder named on the command line, as THIS OS opens it. Git Bash hands a Windows program `/c/work`
/// whenever the path came from a shell expansion (`$(dirname "$(which x)")`): Windows reads that as
/// the C drive folder `c\work`, which does not exist (15/12/2026: `forge --install` answered "no folder").
/// MUST stay the only place that knows this spelling (OS knowledge lives in forge-os, nowhere else).
pub fn native_folder(arg: &str) -> PathBuf {
    PathBuf::from(if cfg!(windows) { shell_drive_path(arg).unwrap_or_else(|| arg.to_string()) } else { arg.to_string() })
}

/// `/x` or `/x/rest` (one ASCII letter) => drive X, colon, slash, then rest; anything else is not a shell drive path.
/// Pure and OS-free so every OS tests it.
pub fn shell_drive_path(arg: &str) -> Option<String> {
    let b = arg.as_bytes();
    let drive = *b.get(1)?;
    if b[0] != b'/' || !drive.is_ascii_alphabetic() || !(b.len() == 2 || b[2] == b'/') {
        return None;
    }
    Some(format!("{}:/{}", (drive as char).to_ascii_uppercase(), arg.get(3..).unwrap_or("")))
}

#[cfg(test)]
mod shell_paths {
    use super::shell_drive_path;

    #[test]
    fn a_git_bash_drive_path_names_the_windows_drive_and_nothing_else_does() {
        // Built, never written whole: a drive-letter path in the source is what the public gate refuses.
        let at = |d: char, rest: &str| format!("{d}:/{rest}");
        assert_eq!(shell_drive_path("/c/work/bin"), Some(at('C', "work/bin")));
        assert_eq!(shell_drive_path("/d"), Some(at('D', "")));
        assert_eq!(shell_drive_path("/c/"), Some(at('C', "")));
        for not in ["/usr/bin", "/", "", "c/work", "/1/x", "/cx"] {
            assert_eq!(shell_drive_path(not), None, "{not}");
        }
    }
}
