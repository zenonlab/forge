//! THE ONLY OS KNOWLEDGE of forge: the machine-wide lock, what the machine has left, starting cargo in its
//! own process group and stopping ONLY that tree, file-tree size/copy/removal, modification times.
//! `std` only. `unsafe` lives ONLY in the Windows FFI block below (kernel32, documented signatures).
//! A build forge starts dies with forge, however forge dies (`TreeGuard`: a guard process on Unix, a job
//! object on Windows).
//! WARNING: a stop is NEVER a wide kill (no `pkill cargo`, no machine-wide taskkill): only the tree forge
//! started. A wide kill would end another session's build or an unrelated tool.
//! WARNING: the lock is the KERNEL's, released when its holder dies (Windows named mutex: an abandoned mutex
//! is handed to the next waiter; Unix `flock`). Never a pid file.

use std::fs::File;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub use forge_decide::Reading;

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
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
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    PathBuf::from(format!("/tmp/forge-{safe}.lock"))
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
}

/// The word forge writes to its guard when the build ended or forge stopped it: the guard stops nothing.
#[cfg(unix)]
const GUARD_RELEASE: &[u8] = b"released\n";

/// Starts `program args` in `dir` with `env`, in ITS OWN process group, stdio inherited (the caller sees
/// cargo live), its tree bound to forge's life (`TreeGuard`). No guard = no build (fail-closed).
pub fn start(program: &str, args: &[String], dir: &Path, env: &[(&str, String)]) -> Result<(Child, TreeGuard), String> {
    let mut c = Command::new(program);
    c.args(args).current_dir(dir).envs(env.iter().map(|(k, v)| (*k, v)));
    let refused = |e: std::io::Error| format!("REFUSED: cannot start {program} in {} ({e})", dir.display());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let exe = std::env::current_exe().map_err(|e| format!("REFUSED: forge cannot find itself to guard its build ({e})"))?;
        let mut g = Command::new(exe);
        g.arg("--guard").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        let mut guard = g.spawn().map_err(|e| format!("REFUSED: cannot start the guard of the build ({e})"))?;
        let mut tree = TreeGuard { tree: guard.id(), guard: Some((guard.stdin.take(), guard)) };
        c.process_group(tree.tree as i32);
        match c.spawn() {
            Ok(child) => Ok((child, tree)),
            Err(e) => {
                tree.release();
                Err(refused(e))
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        win::kill_tree_with_me()?;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        c.creation_flags(CREATE_NEW_PROCESS_GROUP);
        let child = c.spawn().map_err(refused)?;
        let tree = child.id();
        Ok((child, TreeGuard { tree }))
    }
}

impl TreeGuard {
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

/// Environment handing `var=value` to the child and, on Windows, ACROSS WSL: WSLENV lists the variables
/// WSL carries from Windows to Linux processes and back (Microsoft, "Share environment variables between
/// Windows and WSL"; a bare name = carried as it is, both ways). Without it a Linux child never sees `var`.
pub fn hand_down(var: &'static str, value: &str) -> Vec<(&'static str, String)> {
    let own = (var, value.to_string());
    #[cfg(windows)]
    {
        let cur = std::env::var("WSLENV").unwrap_or_default();
        if !cur.split(':').any(|e| e.split('/').next() == Some(var)) {
            return vec![own, ("WSLENV", if cur.is_empty() { var.to_string() } else { format!("{cur}:{var}") })];
        }
    }
    vec![own]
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

/// Removes a whole tree; returns the bytes it held (counted before, never re-read from the disk).
pub fn remove_tree(p: &Path) -> Result<u64, String> {
    let n = tree_bytes(p, &|_| false);
    std::fs::remove_dir_all(p).map_err(|e| format!("{} ({e})", p.display()))?;
    Ok(n)
}

/// `rustc -vV` (the toolchain is part of the library cache's fingerprint).
pub fn rustc_version() -> String {
    Command::new("rustc").arg("-vV").stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

#[cfg(unix)]
mod unix {
    use std::path::Path;
    use std::process::{Command, Stdio};

    /// (MemAvailable, CommitLimit - Committed_AS) in MB from /proc/meminfo; `None` where absent (macOS).
    pub fn memory() -> (Option<u64>, Option<u64>) {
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
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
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
        static DONE: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
        DONE.get_or_init(|| {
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
            }
            Ok(())
        })
        .clone()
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
}
