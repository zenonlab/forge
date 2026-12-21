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

// ───────── Places: the builds running on this machine, each holding ONE kernel lock while it lives ─────────
// ⚠️ The kernel is the registry: a place is held exactly as long as its build lives (death = released, the
// same guarantee as the machine lock). Its note (what the build reserved) is read ONLY while its lock is held:
// a stale note of a dead build is never believed. NEVER a pid file, a heartbeat or a TTL.

/// Kernel object name of place `i` of the machine lock `lock`.
pub fn place_name(lock: &str, i: usize) -> String {
    format!("{lock}-slot-{i}")
}

/// A name made safe for a machine-wide file: ASCII letters, digits and `-` kept, anything else `_` (a path
/// separator or a space in a project name never escapes the shared folder). The ONE sanitizer of forge-os.
fn file_stem(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

/// How many places: one per logical core (a build gets at least one job; more builds than cores = slower).
pub fn places() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// A small machine-wide file, shared by EVERY user: `/tmp` on Unix, the user's temp folder on Windows (the
/// mutexes are per session there too, `Local\`). Space: one file per place and one per project, a few bytes.
fn shared_file(stem: &str) -> PathBuf {
    let safe = file_stem(stem);
    #[cfg(unix)]
    let dir = PathBuf::from("/tmp");
    #[cfg(windows)]
    let dir = std::env::temp_dir();
    dir.join(format!("forge-{safe}"))
}

fn place_note(lock: &str, i: usize) -> PathBuf {
    shared_file(&format!("{}.note", place_name(lock, i)))
}

/// Writes a shared file another user may have created. ⚠️ Unix: an EXISTING file is opened WITHOUT O_CREAT
/// (fs.protected_regular refuses O_CREAT on another user's file in sticky /tmp), a new one is made 0666 so
/// the next user can rewrite it. A write that fails leaves the old text: notes are believed only while held.
fn write_shared(path: &Path, text: &str) {
    use std::io::Write;
    let opened = std::fs::OpenOptions::new().write(true).truncate(true).open(path).or_else(|_| {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666));
        }
        Ok::<File, std::io::Error>(f)
    });
    if let Ok(mut f) = opened {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Where a project's measured need lives: it must SURVIVE a reboot, or every project builds alone again on
/// 1 GB a job after each start (Arch mounts /tmp as a tmpfs: measured 06/12/2026, every need gone after the
/// bench VM restarted). Unix: /var/tmp, "preserved between system reboots" (FHS 3.0, 5.15), shared and sticky
/// like /tmp; Windows: the temp folder, already kept. ⚠️ NEVER /tmp for a need (place notes may: they are
/// believed only while their place is held).
pub fn need_file(project: &str) -> PathBuf {
    let f = shared_file(&format!("need-{project}"));
    if cfg!(unix) { Path::new("/var/tmp").join(f.file_name().expect("shared_file names a file")) } else { f }
}

/// The biggest growth of a project's RAM-disk target measured by a successful build (MB), kept beside its need.
/// 🛑 File `<project>.growth`: the growth of the target's OWN tree (`tree_mb`). The older `<project>.disk` held the
/// drive's free-space drop, which counted every other build writing to the same disk (2 332 MB kept for a 283 MB
/// target, 20/12/2026): never read again, removed at the first new measure.
pub fn read_disk_need(project: &str) -> Option<u64> {
    let f = need_file(&format!("{project}.growth"));
    std::fs::read_to_string(f).ok()?.trim().parse().ok()
}

/// Records what a successful build wrote to ITS target: the target's tree now minus `before_mb` (`tree_mb` read
/// before the build). 🛑 THE ONLY way a growth is written: it takes the target, never a number, so no shared
/// reading (drive free space, machine memory) can ever become one project's need again (class closed 20/12/2026).
pub fn record_own_growth(project: &str, target: &Path, before_mb: u64) {
    store_growth(project, forge_decide::own_growth_mb(before_mb, tree_mb(target)));
}

/// Writes it, never lower than what is known (a small build writes little; the next full one would not fit).
fn store_growth(project: &str, grown_mb: u64) {
    // ⚠️ 0 IS a measure (a runner writing elsewhere, e.g. the coquille in WSL): never left « unmeasured ».
    let keep = read_disk_need(project).unwrap_or(0).max(grown_mb);
    write_shared(&need_file(&format!("{project}.growth")), &format!("{keep}\n"));
    let _ = std::fs::remove_file(need_file(&format!("{project}.disk")));
}

/// What a build target holds, in MB: the files of ITS tree only, never the drive's free space (shared with every
/// other build writing to the same disk).
pub fn tree_mb(target: &Path) -> u64 {
    tree_bytes(target, &|_| false) / (1024 * 1024)
}

/// The last successful build of a project: its key (`forge_decide::build_key`) and the newest source time at its
/// start, kept beside its need (`<project>.last`, one line `<ms>\t<key>`): what the next build compares its rebuilt
/// units against.
pub fn read_last_build(project: &str) -> Option<(String, u128)> {
    let t = std::fs::read_to_string(need_file(&format!("{project}.last"))).ok()?;
    let (ms, key) = t.trim_end().split_once('\t')?;
    Some((key.to_string(), ms.parse().ok()?))
}

pub fn write_last_build(project: &str, key: &str, newest_ms: u128) {
    write_shared(&need_file(&format!("{project}.last")), &format!("{newest_ms}\t{key}\n"));
}

/// The room a project's in-ceiling RAM disk had left after its last successful build (runner's
/// `ram-disk-free-mb`), kept beside its need. The LATEST value, never a maximum: it is a bound, not a need.
pub fn read_disk_free(project: &str) -> Option<u64> {
    std::fs::read_to_string(need_file(&format!("{project}.free"))).ok()?.trim().parse().ok()
}

pub fn write_disk_free(project: &str, free_mb: u64) {
    write_shared(&need_file(&format!("{project}.free")), &format!("{free_mb}\n"));
}

/// The need a build of `project` asks the door NOW: none while it is provisional (measured crowded: alone, as
/// unmeasured), else the stored need, its RAM disk bounded by the room that disk has left (`forge_decide::admitted_need`). ⚠️ Every ADMISSION reads this; the stored need (read_need) is
/// only for measuring and growing it, never lowered by the bound.
pub fn need_now(project: &str) -> Option<forge_decide::Need> {
    forge_decide::admitted_need(read_need(project), need_is_provisional(project), read_disk_free(project))
}

/// A project's need on THIS machine, as its last lone build left it: "<per job MB> <whole build MB> <in-ceiling RAM disk MB>".
pub fn read_need(project: &str) -> Option<forge_decide::Need> {
    let text = std::fs::read_to_string(need_file(project)).ok()?;
    let n: Vec<u64> = text.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    match n[..] {
        // Two numbers = written before the in-ceiling RAM disk was measured (none known).
        [per_job_mb, whole_mb] if per_job_mb > 0 && whole_mb > 0 => Some(forge_decide::Need { per_job_mb, whole_mb, inside_mb: 0 }),
        [per_job_mb, whole_mb, inside_mb] if per_job_mb > 0 && whole_mb > 0 => Some(forge_decide::Need { per_job_mb, whole_mb, inside_mb }),
        _ => None,
    }
}

pub fn write_need(project: &str, need: forge_decide::Need) {
    write_shared(&need_file(project), &format!("{} {} {}\n", need.per_job_mb, need.whole_mb, need.inside_mb));
}

/// Whether the stored need was measured CROWDED (`forge_decide::next_need`): a marker file beside the need.
pub fn need_is_provisional(project: &str) -> bool {
    need_file(&format!("{project}.crowded")).is_file()
}

pub fn set_need_provisional(project: &str, provisional: bool) {
    let f = need_file(&format!("{project}.crowded"));
    if provisional {
        write_shared(&f, "measured beside other builds: the next lone build replaces it\n");
    } else {
        let _ = std::fs::remove_file(f);
    }
}

/// A place this build holds: released when dropped or when the process dies.
pub struct Place {
    pub index: usize,
    pub name: String,
    /// When it was taken (ms since 1970): the youngest build gives way first.
    pub started: u64,
    _lock: MachineLock,
}

impl Place {
    /// THE TRINITY, rule 3 (2026-12-20): a build that WAITS holds nothing. Rewrites what this place reserves in its
    /// note (read by every other build's arbiter). Paid: a build waiting at the memory door kept 5 590 MB reserved
    /// 39 minutes, every other build waited behind it, nothing compiled. ⚠️ Called only by forge's `door_wait`.
    pub fn reserve(&self, lock: &str, reserved_mb: u64, start_ram_mb: u64, jobs: u32) {
        write_shared(&place_note(lock, self.index), &format!("{reserved_mb} {start_ram_mb} {} {jobs}\n", self.started));
    }
}

/// A running build as its note says: reserved MB, RAM available when it started, start time (ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Running {
    pub index: usize,
    pub reserved_mb: u64,
    pub start_ram_mb: u64,
    /// Its cargo jobs (shown by --status). NOT capped to the free cores: measured 06/12/2026, 4 projects took
    /// 10.7 s capped against 8.3 s uncapped (a build rarely fills its jobs; low priority shares the cores).
    pub jobs: u32,
    pub started: u64,
}

/// Takes the first free place and writes its note. `None` = every place is held.
pub fn take_place(lock: &str, reserved_mb: u64, start_ram_mb: u64, jobs: u32) -> Result<Option<Place>, String> {
    for i in 0..places() {
        let name = place_name(lock, i);
        if let Some(l) = try_lock(&name)? {
            let started = now_ms();
            write_shared(&place_note(lock, i), &format!("{reserved_mb} {start_ram_mb} {started} {jobs}\n"));
            return Ok(Some(Place { index: i, name, started, _lock: l }));
        }
    }
    Ok(None)
}

/// The builds running now, except `own` (Windows mutexes are recursive: the owner would see its own place free).
pub fn running(lock: &str, own: Option<usize>) -> Vec<Running> {
    let mut out = Vec::new();
    for i in (0..places()).filter(|i| Some(*i) != own) {
        if let Ok(None) = try_lock(&place_name(lock, i)) {
            let text = std::fs::read_to_string(place_note(lock, i)).unwrap_or_default();
            let n: Vec<u64> = text.split_whitespace().filter_map(|w| w.parse().ok()).collect();
            if let [reserved_mb, start_ram_mb, started, jobs] = n[..] {
                out.push(Running { index: i, reserved_mb, start_ram_mb, started, jobs: u32::try_from(jobs).unwrap_or(u32::MAX) });
            } else {
                // Held but its note not written yet (or unreadable): counted, with nothing known reserved.
                out.push(Running { index: i, reserved_mb: 0, start_ram_mb: 0, started: now_ms(), jobs: 1 });
            }
        }
    }
    out
}

/// Blocks until place `i` is released (its build ended or died): the KERNEL wakes this thread.
pub fn wait_place(lock: &str, i: usize) -> Result<(), String> {
    drop(self::lock(&place_name(lock, i))?);
    Ok(())
}

/// THE TRINITY, rule 3: `wait_place`, never longer than `limit`. `Ok(false)` = the limit came first: the caller gives
/// up and exits (the waiting thread, still blocked in the kernel, ends with the process: nothing is held by it).
/// A thread, not a timed lock: flock has no timeout, and one way for the three systems.
pub fn wait_place_within(lock: &str, i: usize, limit: std::time::Duration) -> Result<bool, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let name = place_name(lock, i);
    std::thread::spawn(move || {
        let _ = tx.send(self::lock(&name).map(drop));
    });
    match rx.recv_timeout(limit) {
        Ok(r) => r.map(|()| true),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(false),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err("waiting for a place: the waiting thread ended".into()),
    }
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

/// What the memory door promised to jobs that are NOT builds (a bench VM, local AI) and they may still take (MB).
/// ⚠️ Builds are excluded: the arbiter counts them itself (still_reserved). A door it cannot read counts 0 here,
/// and the door itself then refuses by name: never a guess made twice.
pub fn door_promised_mb() -> u64 {
    let Ok(s) = admit::settings() else { return 0 };
    admit::holders(&s).iter().filter(|h| !h.name.starts_with(BUILD_JOB)).map(|h| h.may_grow_mb()).sum()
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
        let exe = std::env::current_exe().map_err(|e| format!("REFUSED: forge cannot find itself to guard its build ({e})"))?;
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
        })
        .map_err(refused)?;
        let (child, hold) = job.into_parts();
        let tree = child.id();
        Ok((child, TreeGuard { tree, hold: Some(hold) }))
    }
}

impl TreeGuard {
    /// The memory ceiling the door gave the build (MB).
    pub fn ceiling_mb(&self) -> Option<u64> {
        self.hold.as_ref().map(admit::Hold::max_mb)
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

/// Runs one command to its end in `dir` (stdio inherited), its exit code or why it could not start.
pub fn run(words: &[String], dir: &Path) -> Result<i32, String> {
    let (program, args) = words.split_first().ok_or("empty command")?;
    Command::new(program).args(args).current_dir(dir).stdin(Stdio::null()).status().map(|s| s.code().unwrap_or(1)).map_err(|e| format!("cannot start {program} ({e})"))
}

/// Stops the child's whole tree, and only it.
/// `pid` is the child `start` returned (its process group on Unix: the whole group goes).
pub fn stop_tree(pid: u32) {
    #[cfg(unix)]
    let _ = Command::new("kill").arg("-KILL").arg(format!("-{pid}")).stdin(Stdio::null()).status();
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// `admit` next to this forge (the service's copy carries its own), else on the PATH: the door's command, for a lease.
pub fn admit_program() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "admit.exe" } else { "admit" };
    let near = std::env::current_exe().ok().and_then(|f| f.parent().map(|d| d.join(exe)));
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
mod rebuilt_tests {
    use super::*;

    /// A unit counts as rebuilt by the date of a FILE in its folder, in a profile or a triple's profile.
    #[test]
    fn a_build_counts_the_units_it_rebuilt_per_profile() {
        let t = std::env::temp_dir().join(format!("forge-rebuilt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for (unit, new) in [("debug/.fingerprint/a-1", true), ("debug/.fingerprint/b-2", false), ("debug/.fingerprint/c-3", false), ("x86/release/.fingerprint/d-4", true)] {
            let d = t.join(unit);
            std::fs::create_dir_all(&d).unwrap();
            let f = std::fs::File::create(d.join("lib-x")).unwrap();
            if !new {
                f.set_modified(old).unwrap();
            }
        }
        std::fs::create_dir_all(t.join("debug/deps")).unwrap();
        let since = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        assert_eq!(rebuilt_units(&t, since), [("debug".to_string(), 1, 3), ("x86/release".to_string(), 1, 1)]);
        assert!(rebuilt_units(&t.join("none"), since).is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }

    /// A target's size is the files of ITS tree only: a neighbour on the same drive never counts.
    #[test]
    fn a_targets_size_counts_its_own_tree_only() {
        let t = std::env::temp_dir().join(format!("forge-tree-mb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("own/debug")).unwrap();
        std::fs::create_dir_all(t.join("neighbour")).unwrap();
        std::fs::write(t.join("own/debug/a"), vec![0u8; 2 * 1024 * 1024]).unwrap();
        std::fs::write(t.join("neighbour/b"), vec![0u8; 3 * 1024 * 1024]).unwrap();
        assert_eq!(tree_mb(&t.join("own")), 2);
        assert_eq!(tree_mb(&t.join("none")), 0);
        let _ = std::fs::remove_dir_all(&t);
    }
}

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
    let (program, args) = words.split_first().ok_or("empty command")?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = unit; // a systemd unit name: Linux only, Windows has no such thing
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        keep_own_std_handles_from_children();
        let go = |flags: u32| Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(flags).spawn();
        let base = OUTLIVING_FLAGS_WINDOWS;
        // A job that refuses breakaway answers « access denied »: then the keeper stays in it (it lives as long as the job).
        go(base | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| go(base)).map(|c| c.id()).map_err(|e| format!("cannot start {program} ({e})"))
    }
    #[cfg(target_os = "linux")]
    {
        let mut c = Command::new("systemd-run");
        c.args(["--quiet", "--collect", "--unit", unit, "--"]).arg(program).args(args);
        let ok = c.stdin(Stdio::null()).status().map_err(|e| format!("cannot start systemd-run ({e})"))?;
        if !ok.success() {
            return Err(format!("systemd-run --unit {unit} ended {ok}"));
        }
        Ok(0)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::os::unix::process::CommandExt;
        let _ = unit;
        Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().map(|c| c.id()).map_err(|e| format!("cannot start {program} ({e})"))
    }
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
    let _ = Command::new("kill").arg("-KILL").arg(pid.to_string()).stdin(Stdio::null()).stderr(Stdio::null()).status();
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// What a build recompiled, read from cargo's own record: one folder per unit (crate, build script) in each
/// `.fingerprint` of the target (`<profile>/.fingerprint`, `<triple>/<profile>/.fingerprint`); a unit was rebuilt when a
/// file of its folder was written at or after `since`. Returns `(profile folder, rebuilt, units)`, profiles with no
/// unit left out. WARNING: never the folder's own date: Windows does not move it when a file inside is rewritten.
/// The proof of « compile only what is needed » (operator 2026-12-20): every build says it, nobody has to ask.
pub fn rebuilt_units(target: &Path, since: std::time::SystemTime) -> Vec<(String, usize, usize)> {
    // An unreadable unit folder yields no file, so it is never counted as rebuilt.
    let fresh = |unit: &Path| {
        std::fs::read_dir(unit).into_iter().flatten().flatten().any(|f| f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t >= since))
    };
    let mut out = Vec::new();
    let mut look = |profile: &Path, name: String| {
        let Ok(rd) = std::fs::read_dir(profile.join(".fingerprint")) else { return };
        let units: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
        if !units.is_empty() {
            out.push((name, units.iter().filter(|u| fresh(u)).count(), units.len()));
        }
    };
    let Ok(rd) = std::fs::read_dir(target) else { return out };
    for e in rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        let n = e.file_name().to_string_lossy().into_owned();
        look(&e.path(), n.clone());
        if let Ok(inner) = std::fs::read_dir(e.path()) {
            for i in inner.flatten().filter(|i| i.file_type().is_ok_and(|t| t.is_dir())) {
                look(&i.path(), format!("{n}/{}", i.file_name().to_string_lossy()));
            }
        }
    }
    out.sort();
    out
}

/// Bytes under `p` (symbolic links not followed), skipping relative paths `skip` refuses.
pub fn tree_bytes(p: &Path, skip: &dyn Fn(&str) -> bool) -> u64 {
    fn walk(root: &Path, d: &Path, skip: &dyn Fn(&str) -> bool, total: &mut u64) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
            if skip(&rel) {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(root, &path, skip, total),
                Ok(t) if t.is_file() => *total += e.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    let mut t = 0;
    walk(p, p, skip, &mut t);
    t
}

/// Copies the tree `from` into `to` (created), skipping relative paths `skip` refuses, keeping
/// modification times (cargo judges freshness by them: a copy with new times would rebuild everything).
pub fn copy_tree(from: &Path, to: &Path, skip: &dyn Fn(&str) -> bool) -> Result<u64, String> {
    fn walk(root: &Path, d: &Path, to: &Path, skip: &dyn Fn(&str) -> bool, n: &mut u64) -> Result<(), String> {
        std::fs::create_dir_all(to).map_err(|e| format!("{} ({e})", to.display()))?;
        for e in std::fs::read_dir(d).map_err(|e| format!("{} ({e})", d.display()))?.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
            if skip(&rel) {
                continue;
            }
            let dest = to.join(e.file_name());
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(root, &path, &dest, skip, n)?,
                Ok(t) if t.is_file() => {
                    *n += std::fs::copy(&path, &dest).map_err(|e| format!("{} ({e})", path.display()))?;
                    if let Ok(m) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                        let _ = File::options().write(true).open(&dest).and_then(|f| f.set_modified(m));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    let mut n = 0;
    walk(from, from, to, skip, &mut n)?;
    Ok(n)
}

/// Every file under `root` that `skip` keeps, as `forge_decide::sync_plan` compares them (relative path with
/// `/`, size, modification time in ns). An unreadable entry is left out (it is then copied again, never lost).
pub fn list_tree(root: &Path, skip: &dyn Fn(&str) -> bool) -> Vec<forge_decide::Listed> {
    fn walk(root: &Path, d: &Path, skip: &dyn Fn(&str) -> bool, out: &mut Vec<forge_decide::Listed>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if skip(&rel) {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(root, &path, skip, out),
                Ok(t) if t.is_file() => {
                    if let Ok(m) = e.metadata() {
                        let ns = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                        out.push((rel, m.len(), ns));
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, skip, &mut out);
    out
}

/// What one `sync_tree` did: files and bytes written, files deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Synced {
    pub files: u64,
    pub bytes: u64,
    pub deleted: u64,
    /// Bytes the parked tree holds once in step (what the park keeps for this project).
    pub kept: u64,
}

/// Makes `to` the copy of `from` (what `skip` keeps), writing ONLY what `forge_decide::sync_plan` says is
/// absent or changed, times kept (cargo judges freshness by them). A file is written beside and renamed in, so
/// a copy cut halfway never leaves a truncated artifact that looks fresh. Same code on every system (std only).
pub fn sync_tree(from: &Path, to: &Path, skip: &dyn Fn(&str) -> bool) -> Result<Synced, String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{} ({e})", to.display()))?;
    let source = list_tree(from, skip);
    let (copy, delete) = forge_decide::sync_plan(&source, &list_tree(to, skip));
    let mut done = Synced { files: 0, bytes: 0, deleted: 0, kept: source.iter().map(|(_, s, _)| s).sum() };
    for rel in &copy {
        let (src, dst) = (from.join(rel), to.join(rel));
        if let Some(dir) = dst.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{} ({e})", dir.display()))?;
            for up in std::path::Path::new(rel).ancestors().skip(1) {
                same_owner(&from.join(up), &to.join(up));
            }
        }
        let part = dst.with_file_name(format!("{}.forge-part", dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        done.bytes += std::fs::copy(&src, &part).map_err(|e| format!("{} ({e})", src.display()))?;
        if let Ok(m) = std::fs::metadata(&src).and_then(|m| m.modified()) {
            File::options().write(true).open(&part).and_then(|f| f.set_modified(m)).map_err(|e| format!("{} ({e})", part.display()))?;
        }
        same_owner(&src, &part);
        std::fs::rename(&part, &dst).map_err(|e| format!("{} ({e})", dst.display()))?;
        done.files += 1;
    }
    for rel in &delete {
        if std::fs::remove_file(to.join(rel)).is_ok() {
            done.deleted += 1;
        }
    }
    Ok(done)
}

/// Unix: what the park holds belongs to the owner of what it copies. The Linux evictor runs as root (systemd
/// timer) while builds run as their user: a root-owned park could never be rewritten, trimmed or restored by the
/// user's own build. ⚠️ Best effort ON PURPOSE: a non-root caller cannot give a file away, and then the file is
/// its own, which is right; a park is never refused for an owner. Windows: files carry no such owner here.
pub fn same_owner(source: &Path, copy: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(source) {
            let _ = std::os::unix::fs::chown(copy, Some(m.uid()), Some(m.gid()));
        }
    }
    #[cfg(not(unix))]
    let _ = (source, copy);
}

/// Evicts a build directory; returns the bytes it held (counted before, never re-read from the disk), or
/// `Ok(None)` when a build holds its marker (`hold_building`): then NOTHING is deleted.
pub fn remove_tree(p: &Path) -> Result<Option<u64>, String> {
    remove_tree_with(p, &mut |_| {})
}

/// `remove_tree`, running `before` on the directory once its marker is LOCKED and before anything is deleted:
/// the one place a build directory is parked (`sync_tree`), so a build can never start in it mid-copy.
pub fn remove_tree_with(p: &Path, before: &mut dyn FnMut(&Path)) -> Result<Option<u64>, String> {
    let marker = p.join(forge_decide::BUILDING);
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&marker).map_err(|e| format!("{} ({e})", marker.display()))?;
    match held.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(e)) => return Err(format!("{} ({e})", marker.display())),
    }
    before(p);
    let n = tree_bytes(p, &|_| false);
    let rd = std::fs::read_dir(p).map_err(|e| format!("{} ({e})", p.display()))?;
    for e in rd.flatten() {
        if e.file_name() == forge_decide::BUILDING {
            continue;
        }
        let q = e.path();
        let r = if e.file_type().map(|t| t.is_dir()).unwrap_or(false) { std::fs::remove_dir_all(&q) } else { std::fs::remove_file(&q) };
        r.map_err(|e| format!("{} ({e})", q.display()))?;
    }
    // 🛑 NE JAMAIS effacer la marque ni le dossier (spec/Building.tla, BuildingUnlink.cfg): a kernel lock belongs to
    // the FILE the path named. A build waiting on this marker would lock a removed file, and the next evictor,
    // creating a new marker, would lock it unopposed and empty that RUNNING build. The directory stays, empty but
    // for its marker (`only_marker`: never listed idle again); a build that waited finds it empty and rebuilds.
    drop(held);
    Ok(Some(n))
}

/// TRUE when `dir` holds nothing but its build marker (an evicted build directory, kept for its marker): nothing
/// left to evict. A missing or unreadable directory is FALSE (said by whoever reads it).
pub fn only_marker(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| rd.flatten().all(|e| e.file_name() == forge_decide::BUILDING))
}

/// A build's hold on its build directory, kept for the build's whole life (dropped = released, also when forge dies:
/// the KERNEL's file lock, never a pid file).
pub struct Building {
    _file: File,
}

/// Locks `dir`'s marker (`forge_decide::BUILDING`) for a build, WAITING for an evictor that holds it (the kernel
/// wakes this thread). Every evictor (`remove_tree`, the Windows RAM disk service) only deletes a directory whose
/// marker it could lock: a build in progress is NEVER evicted, by forge for another project or by anyone else.
pub fn hold_building(dir: &Path) -> Result<Building, String> {
    let marker = dir.join(forge_decide::BUILDING);
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&marker).map_err(|e| format!("REFUSED: {} ({e})", marker.display()))?;
    f.lock().map_err(|e| format!("REFUSED: lock {} ({e})", marker.display()))?;
    Ok(Building { _file: f })
}

/// `rustc -vV` (the toolchain is part of the library cache's fingerprint).
pub fn rustc_version() -> String {
    Command::new("rustc").arg("-vV").stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

#[cfg(unix)]
mod unix {
    use std::path::Path;
    use std::process::{Command, Stdio};

    /// (MemAvailable, CommitLimit - Committed_AS) in MB from /proc/meminfo (Linux); macOS: `mac::available_mb`.
    /// ⚠️ NEVER `None` on a supported OS: unknown memory = no room = every build alone on 1 job, and a build
    /// waiting beside another waits for ever (CI macOS, 06/12/2026: the door test hung). Gate:
    /// `memory_is_known_on_every_supported_os`.
    pub fn memory() -> (Option<u64>, Option<u64>) {
        #[cfg(target_os = "macos")]
        {
            (mac::available_mb(), None)
        }
        #[cfg(not(target_os = "macos"))]
        {
            linux_memory()
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    mod mac {
        //! sysctlbyname(3), signature from Apple's documentation; each call writes only into a local of the size given.
        use std::ffi::{c_char, c_int, c_void};
        unsafe extern "C" {
            fn sysctlbyname(name: *const c_char, oldp: *mut c_void, oldlenp: *mut usize, newp: *mut c_void, newlen: usize) -> c_int;
        }
        fn read<T: Default + Copy>(name: &std::ffi::CStr) -> Option<T> {
            let mut v = T::default();
            let mut len = std::mem::size_of::<T>();
            // SAFETY: `v` is a local of `len` bytes; the kernel writes at most `len` bytes and sets `len`.
            let ok = unsafe { sysctlbyname(name.as_ptr(), (&mut v as *mut T).cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
            (ok && len == std::mem::size_of::<T>()).then_some(v)
        }
        /// RAM a build can still take: the physical memory (`hw.memsize`) times the share the kernel counts as
        /// available (`kern.memorystatus_level`, 0-100: the "System-wide memory free percentage" macOS's own
        /// `memory_pressure` reports, free + reclaimable pages).
        pub fn available_mb() -> Option<u64> {
            let total: u64 = read(c"hw.memsize")?;
            let level: c_int = read(c"kern.memorystatus_level")?;
            (0..=100).contains(&level).then(|| total / (1024 * 1024) * level as u64 / 100)
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn linux_memory() -> (Option<u64>, Option<u64>) {
        let Ok(t) = std::fs::read_to_string("/proc/meminfo") else { return (None, None) };
        let kb = |k: &str| t.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<u64>().ok());
        let commit = match (kb("CommitLimit:"), kb("Committed_AS:")) {
            (Some(l), Some(c)) => Some(l.saturating_sub(c) / 1024),
            _ => None,
        };
        (kb("MemAvailable:").map(|v| v / 1024), commit)
    }

    /// Free MB of the file system holding `dir` (POSIX `df -Pk`, on every Unix).
    pub fn disk_free_mb(dir: &Path) -> Option<u64> {
        let o = Command::new("df").arg("-Pk").arg(dir).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        let t = String::from_utf8_lossy(&o.stdout);
        t.lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok().map(|k| k / 1024)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    //! kernel32 calls, signatures from the Win32 documentation. Each `unsafe` block passes only pointers to
    //! locals that outlive the call.
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attributes: *mut c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
        fn ReleaseMutex(handle: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        fn CreateJobObjectW(attributes: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, length: u32) -> i32;
        fn QueryInformationJobObject(job: *mut c_void, class: i32, info: *mut c_void, length: u32, returned: *mut u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentProcessId() -> u32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetProcessTimes(process: *mut c_void, creation: *mut u64, exit: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
        fn GetLastError() -> u32;
    }

    /// PROCESSENTRY32W (tlhelp32.h): ULONG_PTR = usize, MAX_PATH = 260.
    #[repr(C)]
    pub struct ProcessEntry {
        size: u32,
        usage: u32,
        pid: u32,
        default_heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority_base: i32,
        flags: u32,
        exe: [u16; 260],
    }

    /// JOBOBJECT_BASIC_LIMIT_INFORMATION (winnt.h): natural C layout, LARGE_INTEGER = i64, SIZE_T = usize.
    #[repr(C)]
    #[derive(Default)]
    struct BasicLimit {
        per_process_user_time: i64,
        per_job_user_time: i64,
        limit_flags: u32,
        min_working_set: usize,
        max_working_set: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    /// JOBOBJECT_EXTENDED_LIMIT_INFORMATION (winnt.h): basic limits, IO_COUNTERS (six u64), four SIZE_T.
    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimit {
        basic: BasicLimit,
        io: [u64; 6],
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;

    /// Puts THIS process in a new job that kills every process in it when its last handle closes. The handle
    /// is kept for the process's whole life ON PURPOSE (never closed): it closes when forge dies, however it
    /// dies, and the kernel then ends every descendant (they inherit the job). Once per process.
    pub fn kill_tree_with_me() -> Result<(), String> {
        JOB.get_or_init(|| {
            // SAFETY: null attributes and name are documented as allowed; `info` is a local that outlives the
            // call and its exact size is passed; GetCurrentProcess returns a pseudo-handle that needs no close.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
                if job.is_null() {
                    return Err(format!("REFUSED: no job object to bind the build to forge ({})", std::io::Error::last_os_error()));
                }
                let mut info = ExtendedLimit::default();
                info.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = std::mem::size_of::<ExtendedLimit>() as u32;
                if SetInformationJobObject(job, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, (&info as *const ExtendedLimit).cast(), size) == 0
                    || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
                {
                    return Err(format!("REFUSED: forge cannot bind its build to itself (job object: {})", std::io::Error::last_os_error()));
                }
                Ok(job as usize)
            }
        })
        .clone()
        .map(|_| ())
    }

    /// The job of this process (its handle as a number: raw pointers are not Sync).
    static JOB: std::sync::OnceLock<Result<usize, String>> = std::sync::OnceLock::new();

    /// The most memory ONE process of the job ever committed (MB): forge's biggest rustc or linker.
    pub fn peak_process_mb() -> Option<u64> {
        let job = *JOB.get()?.as_ref().ok()?;
        let mut info = ExtendedLimit::default();
        let size = std::mem::size_of::<ExtendedLimit>() as u32;
        // SAFETY: `job` is the job handle this process keeps open for its whole life; `info` is a local of the
        // exact size passed.
        let ok = unsafe { QueryInformationJobObject(job as *mut c_void, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, (&mut info as *mut ExtendedLimit).cast(), size, std::ptr::null_mut()) };
        (ok != 0).then(|| info.peak_process_memory as u64 / MB)
    }

    /// The most memory the whole job ever committed at once (MB): forge and its build together.
    pub fn peak_job_mb() -> Option<u64> {
        let job = *JOB.get()?.as_ref().ok()?;
        let mut info = ExtendedLimit::default();
        let size = std::mem::size_of::<ExtendedLimit>() as u32;
        // SAFETY: as in peak_process_mb.
        let ok = unsafe { QueryInformationJobObject(job as *mut c_void, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, (&mut info as *mut ExtendedLimit).cast(), size, std::ptr::null_mut()) };
        (ok != 0).then(|| info.peak_job_memory as u64 / MB)
    }

    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_ABANDONED: u32 = 0x80;
    const MB: u64 = 1024 * 1024;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    /// An owned mutex handle, released and closed on drop.
    pub struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateMutexW and is owned by this thread (taken by the wait).
            unsafe {
                ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }

    pub fn try_mutex(name: &str) -> Result<Option<Handle>, String> {
        let n = wide(std::ffi::OsStr::new(name));
        // SAFETY: `n` is a NUL-terminated UTF-16 string alive for the call.
        let h = unsafe { CreateMutexW(std::ptr::null_mut(), 0, n.as_ptr()) };
        if h.is_null() {
            return Err(format!("REFUSED: cannot open the machine lock {name}"));
        }
        // SAFETY: `h` is a valid mutex handle. A wait of 0 ms never blocks.
        match unsafe { WaitForSingleObject(h, 0) } {
            // An ABANDONED mutex: its previous holder died; the kernel handed it to us.
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(Handle(h))),
            _ => {
                // SAFETY: we close our own handle; the mutex stays held by its owner.
                unsafe { CloseHandle(h) };
                Ok(None)
            }
        }
    }

    const INFINITE: u32 = u32::MAX;

    pub fn wait_mutex(name: &str) -> Result<Handle, String> {
        let n = wide(std::ffi::OsStr::new(name));
        // SAFETY: `n` is a NUL-terminated UTF-16 string alive for the call.
        let h = unsafe { CreateMutexW(std::ptr::null_mut(), 0, n.as_ptr()) };
        if h.is_null() {
            return Err(format!("REFUSED: cannot open the machine lock {name}"));
        }
        // SAFETY: `h` is a valid mutex handle; the wait returns when this thread owns it (or it was abandoned).
        match unsafe { WaitForSingleObject(h, INFINITE) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Handle(h)),
            _ => {
                // SAFETY: we close our own handle.
                unsafe { CloseHandle(h) };
                Err(format!("REFUSED: waiting for the machine lock {name} failed"))
            }
        }
    }

    /// (available physical RAM, commit headroom) in MB.
    pub fn memory() -> (Option<u64>, Option<u64>) {
        let mut m = MemoryStatusEx { length: std::mem::size_of::<MemoryStatusEx>() as u32, memory_load: 0, total_phys: 0, avail_phys: 0, total_page_file: 0, avail_page_file: 0, total_virtual: 0, avail_virtual: 0, avail_extended_virtual: 0 };
        // SAFETY: `m` is a properly sized and initialised MEMORYSTATUSEX.
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
            return (None, None);
        }
        (Some(m.avail_phys / MB), Some(m.avail_page_file / MB))
    }

    pub fn disk_free_mb(dir: &Path) -> Option<u64> {
        let root = dir.ancestors().last().unwrap_or(dir);
        let w = wide(root.as_os_str());
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: `w` is NUL-terminated; the three outputs are locals.
        (unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) } != 0).then_some(avail / MB)
    }

    const TH32CS_SNAPPROCESS: u32 = 2;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const ERROR_INVALID_PARAMETER: u32 = 87;

    /// The parent pid of `pid`, read from the kernel's process list (`None` = not listed).
    pub fn parent_of(pid: u32) -> Option<u32> {
        // SAFETY: a snapshot handle we close; `e` is a sized, zeroed PROCESSENTRY32W.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return None;
            }
            let mut e: ProcessEntry = std::mem::zeroed();
            e.size = std::mem::size_of::<ProcessEntry>() as u32;
            let mut found = None;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                if e.pid == pid {
                    found = Some(e.parent);
                    break;
                }
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
            found
        }
    }

    fn created(process: *mut c_void) -> Option<u64> {
        let (mut c, mut x, mut k, mut u) = (0u64, 0u64, 0u64, 0u64);
        // SAFETY: four local outputs; `process` is a handle with query rights.
        (unsafe { GetProcessTimes(process, &mut c, &mut x, &mut k, &mut u) } != 0).then_some(c)
    }

    /// Calls `then` on a thread once `pid` ends; at once when it is already gone. `born_before` = the creation
    /// time it must not exceed (a later one is a reused pid, so the process meant is gone). A process we may
    /// not open (another user's) is never watched: `then` is NOT called on a guess.
    pub fn watch_end(pid: u32, born_before: Option<u64>, then: impl FnOnce() + Send + 'static) {
        // SAFETY: OpenProcess returns a handle we own (closed below) or null.
        let h = unsafe { OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            // SAFETY: reads this thread's last error, set by the failed OpenProcess.
            if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
                then();
            }
            return;
        }
        if matches!((created(h), born_before), (Some(c), Some(b)) if c > b) {
            // SAFETY: our own handle.
            unsafe { CloseHandle(h) };
            then();
            return;
        }
        let raw = h as usize;
        std::thread::spawn(move || {
            let h = raw as *mut c_void;
            // SAFETY: the handle stays open until this thread closes it after the kernel signals the exit.
            unsafe {
                WaitForSingleObject(h, INFINITE);
                CloseHandle(h);
            }
            then();
        });
    }

    pub fn on_caller_end(then: fn()) {
        // SAFETY: pseudo-handle and pid of this process, never closed.
        let (me, mine) = unsafe { (GetCurrentProcessId(), created(GetCurrentProcess())) };
        if let Some(parent) = parent_of(me) {
            watch_end(parent, mine, then);
        }
    }

    #[cfg(test)]
    mod tests {
        use std::io::Write;
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        use std::time::Duration;

        /// The kernel names our child's parent, and its end is seen when it ends, not before (07/12/2026: forge
        /// outlived its caller twice). The 5 s bound only keeps a broken watch from hanging the suite.
        #[test]
        fn a_process_end_is_seen_by_the_kernel_and_its_parent_is_named() {
            let mut c = Command::new("findstr").arg("x").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().expect("findstr");
            assert_eq!(super::parent_of(c.id()), Some(std::process::id()), "the child's parent is this test");
            let (tx, rx) = mpsc::channel();
            super::watch_end(c.id(), None, move || tx.send(()).expect("send"));
            assert!(rx.try_recv().is_err(), "a living process is not reported ended");
            c.stdin.take().expect("stdin").write_all(b"").expect("write");
            c.wait().expect("wait");
            rx.recv_timeout(Duration::from_secs(5)).expect("its end was never seen");
            let (tx, rx) = mpsc::channel();
            super::watch_end(c.id(), Some(0), move || tx.send(()).expect("send"));
            rx.recv_timeout(Duration::from_secs(5)).expect("a gone (or reused) pid is reported ended at once");
        }
    }
}

#[cfg(test)]
mod eviction {
    /// A park writes a tree once, then only what changed; times are kept (cargo trusts them); what the source
    /// lost is deleted. Real files, std only: the same on every system the CI runs.
    #[test]
    fn a_park_writes_only_what_changed_and_keeps_times() {
        let d = std::env::temp_dir().join(format!("forge-park-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (from, to) = (d.join("from"), d.join("to"));
        std::fs::create_dir_all(from.join("debug/deps")).unwrap();
        std::fs::create_dir_all(from.join("debug/incremental")).unwrap();
        std::fs::write(from.join("debug/deps/a.rlib"), [1u8; 100]).unwrap();
        std::fs::write(from.join("debug/deps/b.rlib"), [2u8; 50]).unwrap();
        std::fs::write(from.join("debug/incremental/x"), [3u8; 70]).unwrap();
        let skip = |r: &str| forge_decide::park_leaves_out(r);
        let first = super::sync_tree(&from, &to, &skip).unwrap();
        assert_eq!((first.files, first.bytes), (2, 150), "the first park missed a file or kept incremental");
        let t = |p: &std::path::Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(t(&from.join("debug/deps/a.rlib")), t(&to.join("debug/deps/a.rlib")), "a parked file lost its time");
        assert_eq!(super::sync_tree(&from, &to, &skip).unwrap(), super::Synced { files: 0, bytes: 0, deleted: 0, kept: 150 }, "an unchanged tree was written again");
        std::fs::write(from.join("debug/deps/b.rlib"), [9u8; 60]).unwrap();
        std::fs::remove_file(from.join("debug/deps/a.rlib")).unwrap();
        assert_eq!(super::sync_tree(&from, &to, &skip).unwrap(), super::Synced { files: 1, bytes: 60, deleted: 1, kept: 60 });
        assert!(!to.join("debug/deps/a.rlib").exists() && !to.join("debug/incremental").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Unix: a parked file and its folders keep the owner (user AND group) of what they copy, so the root evictor
    /// never leaves the user's build a park it cannot rewrite. A non-root run proves the path and the group; the
    /// cross-user case needs root (the Linux evictor), proven on the machine.
    #[cfg(unix)]
    #[test]
    fn a_parked_file_keeps_the_owner_of_its_source() {
        use std::os::unix::fs::MetadataExt;
        let d = std::env::temp_dir().join(format!("forge-park-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (from, to) = (d.join("from"), d.join("to"));
        std::fs::create_dir_all(from.join("debug/deps")).unwrap();
        std::fs::write(from.join("debug/deps/a.rlib"), [1u8; 10]).unwrap();
        super::sync_tree(&from, &to, &|r| forge_decide::park_leaves_out(r)).unwrap();
        let who = |p: &std::path::Path| std::fs::metadata(p).map(|m| (m.uid(), m.gid())).unwrap();
        for rel in ["debug/deps/a.rlib", "debug/deps", "debug", ""] {
            assert_eq!(who(&from.join(rel)), who(&to.join(rel)), "{rel:?} changed owner in the park");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A build directory whose marker a build holds is NEVER touched by an eviction; once released it is emptied but
    /// for its marker, which stays (spec/Building.tla). Red on a sabotage: the lock not tried (a build's files deleted
    /// under it), or the marker removed (a build waiting on it would lock a removed file).
    #[test]
    fn a_directory_a_build_holds_is_never_evicted_and_an_idle_one_goes_whole() {
        let d = std::env::temp_dir().join(format!("forge-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("debug/deps")).unwrap();
        std::fs::write(d.join("debug/deps/a.rlib"), [0u8; 1000]).unwrap();
        let held = super::hold_building(&d).unwrap();
        assert_eq!(super::remove_tree(&d), Ok(None), "a held directory was evicted");
        assert!(d.join("debug/deps/a.rlib").exists(), "a held directory lost a file");
        drop(held);
        assert_eq!(super::remove_tree(&d), Ok(Some(1000)));
        assert!(d.join(forge_decide::BUILDING).is_file() && super::only_marker(&d), "emptied, its marker kept");
        // A directory left by a forge older than the marker (never held) is idle too, and is emptied.
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::create_dir_all(d.join("debug")).unwrap();
        std::fs::write(d.join("debug/b.rlib"), [0u8; 10]).unwrap();
        assert!(!super::only_marker(&d), "a directory with content is not empty");
        assert_eq!(super::remove_tree(&d), Ok(Some(10)), "a directory without a marker was not evicted");
        assert!(super::only_marker(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// spec/Building.tla, BuildingUnlink.cfg: the marker an evictor locked is the same FILE a build waiting on it
    /// gets, before and after the eviction: a later evictor's try then finds it held. Sabotage: removing the marker.
    #[test]
    fn a_build_waiting_on_an_eviction_holds_the_marker_every_later_evictor_tries() {
        let d = std::env::temp_dir().join(format!("forge-evict-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("debug")).unwrap();
        std::fs::write(d.join("debug/a.rlib"), [0u8; 10]).unwrap();
        // The build opened the marker before the evictor ran (it waits on it, here: holds it after the eviction).
        let early = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(d.join(forge_decide::BUILDING)).unwrap();
        assert_eq!(super::remove_tree(&d), Ok(Some(10)));
        early.lock().unwrap();
        std::fs::write(d.join("made-by-the-build"), b"x").unwrap();
        assert_eq!(super::remove_tree(&d), Ok(None), "a later evictor emptied the build that had waited");
        assert!(d.join("made-by-the-build").is_file());
        drop(early);
        let _ = std::fs::remove_dir_all(&d);
    }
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
        let words: Vec<String> = ["cmd", "/d", "/c", "ping -n 5 127.0.0.1 >nul"].iter().map(|w| w.to_string()).collect();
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

    #[test]
    fn a_shared_file_keeps_letters_digits_and_dashes_only() {
        assert_eq!(super::file_stem("my-app 2/../x"), "my-app_2____x");
        assert!(super::shared_file("my-app").ends_with("forge-my-app"));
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

#[cfg(test)]
mod bounded_wait {
    /// THE TRINITY, rule 3: a wait for a place ends at its limit while the place stays held, and at once when the
    /// place is free. Sabotage seen red: `recv()` without the limit (the test then never ends: its runner cuts it).
    #[test]
    fn a_wait_for_a_place_ends_at_its_limit() {
        let lock = format!("forge-test-bounded-{}", std::process::id());
        let held = super::take_place(&lock, 0, 0, 1).unwrap().expect("a free place");
        let began = std::time::Instant::now();
        assert_eq!(super::wait_place_within(&lock, held.index, std::time::Duration::from_millis(300)), Ok(false));
        assert!(began.elapsed() < std::time::Duration::from_secs(5), "{:?}", began.elapsed());
        let i = held.index;
        drop(held);
        assert_eq!(super::wait_place_within(&lock, i, std::time::Duration::from_secs(5)), Ok(true));
    }
}
