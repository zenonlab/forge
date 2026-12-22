//! What only a Unix knows: the memory left (Linux, macOS) and the room of a file system.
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
