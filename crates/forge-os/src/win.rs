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
    fn CreateSemaphoreW(attributes: *mut c_void, initial: i32, maximum: i32, name: *const u16) -> *mut c_void;
    fn ReleaseSemaphore(handle: *mut c_void, count: i32, previous: *mut i32) -> i32;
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
/// A child may leave the job, and ONLY one started with `CREATE_BREAKAWAY_FROM_JOB` does (`start_outliving`). NE PAS
/// retirer (2026-12-23: the keeper of a memory lease died with the forge that declared it, 733 MB under no lease).
const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0800;

/// Puts THIS process in a new job that kills every process in it when its last handle closes. The handle
/// is kept for the process's whole life ON PURPOSE (never closed): it closes when forge dies, however it
/// dies, and the kernel then ends every descendant (they inherit the job), but those `start_outliving` started. Once per process.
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
            info.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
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
const ERROR_ALREADY_EXISTS: u32 = 183;

/// The jobserver of one build (`tokens.rs`): a named semaphore, one count a token. A handle is a number here: raw
/// pointers are not Send, and the kernel lets any thread use it.
pub struct Reserve(usize);

impl Reserve {
    pub fn new(_temp: &Path) -> Result<(Reserve, String), String> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        loop {
            let name = format!("forge-jobs-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
            let n = wide(std::ffi::OsStr::new(&name));
            // SAFETY: `n` is a NUL-terminated UTF-16 string alive for the call; the last error is read at once.
            let (h, taken) = unsafe {
                let h = CreateSemaphoreW(std::ptr::null_mut(), 0, i32::MAX, n.as_ptr());
                (h, GetLastError() == ERROR_ALREADY_EXISTS)
            };
            if h.is_null() {
                return Err(format!("no semaphore ({})", std::io::Error::last_os_error()));
            }
            let own = Reserve(h as usize);
            // Another build's (its number reused while a child still holds it): never shared.
            if !taken {
                return Ok((own, name));
            }
        }
    }

    pub fn put(&self, tokens: u32) -> bool {
        // SAFETY: our own open handle; the previous count is not asked.
        unsafe { ReleaseSemaphore(self.0 as *mut c_void, i32::try_from(tokens).unwrap_or(i32::MAX), std::ptr::null_mut()) != 0 }
    }

    pub fn take(&self) -> bool {
        // SAFETY: our own open handle, kept open by the caller for the whole wait.
        unsafe { WaitForSingleObject(self.0 as *mut c_void, INFINITE) == WAIT_OBJECT_0 }
    }

    /// Nothing to do here: the name goes with the last handle, and it is never used twice.
    pub fn unname(&self) {}
}

impl Drop for Reserve {
    fn drop(&mut self) {
        // SAFETY: the handle CreateSemaphoreW gave us, closed once.
        unsafe { CloseHandle(self.0 as *mut c_void) };
    }
}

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

    /// Everything a process bound to its job started ends with it, however it ends: this test starts ITSELF as that
    /// process (it binds, starts a program that lasts 30 s, writes its number, leaves at once).
    #[test]
    fn what_a_bound_process_started_ends_with_it() {
        const ROLE: &str = "FORGE_OS_TEST_BOUND";
        if let Ok(note) = std::env::var(ROLE) {
            super::kill_tree_with_me().expect("the job is refused");
            let lasting = Command::new("waitfor").args(["/t", "30", &format!("forgebound{}", std::process::id())]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("waitfor");
            assert!(super::peak_process_mb().is_some(), "the job counts its processes");
            std::fs::write(note, lasting.id().to_string()).expect("note");
            std::process::exit(0);
        }
        let note = std::env::temp_dir().join(format!("forge-os-bound-{}", std::process::id()));
        let me = std::env::current_exe().expect("this test");
        let o = Command::new(me).args(["--exact", "win::tests::what_a_bound_process_started_ends_with_it"]).env(ROLE, &note).output().expect("this test, bound");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        let lasting: u32 = std::fs::read_to_string(&note).expect("it never started its program").parse().expect("a number");
        let _ = std::fs::remove_file(&note);
        let (tx, rx) = mpsc::channel();
        super::watch_end(lasting, None, move || tx.send(()).expect("send"));
        rx.recv_timeout(Duration::from_secs(5)).expect("the program outlived the process that started it");
    }

    /// The one exception: what `start_outliving` starts (a lease's keeper) stays when the bound process ends. Asked
    /// 500 ms after that end: the kernel ends a job's processes as its last handle closes.
    #[test]
    fn what_must_outlive_a_bound_process_does() {
        const ROLE: &str = "FORGE_OS_TEST_OUTLIVED";
        if let Ok(note) = std::env::var(ROLE) {
            super::kill_tree_with_me().expect("the job is refused");
            let words = ["waitfor", "/t", "30", &format!("forgeoutlives{}", std::process::id())].map(String::from);
            std::fs::write(note, crate::start_outliving(&words, "unused").expect("waitfor").to_string()).expect("note");
            std::process::exit(0);
        }
        let note = std::env::temp_dir().join(format!("forge-os-outlived-{}", std::process::id()));
        let me = std::env::current_exe().expect("this test");
        let o = Command::new(me).args(["--exact", "win::tests::what_must_outlive_a_bound_process_does"]).env(ROLE, &note).output().expect("this test, bound");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        let keeper: u32 = std::fs::read_to_string(&note).expect("it never started its program").parse().expect("a number");
        let _ = std::fs::remove_file(&note);
        let (tx, rx) = mpsc::channel();
        super::watch_end(keeper, None, move || tx.send(()).expect("send"));
        let ended = rx.recv_timeout(Duration::from_millis(500)).is_ok();
        crate::end_process(keeper);
        assert!(!ended, "the keeper ended with the process that started it");
    }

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
