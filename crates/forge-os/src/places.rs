//! The builds running on this machine (places), and the small files every user of it shares.

use super::*;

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
pub(crate) fn file_stem(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

/// How many places: one per logical core (a build gets at least one job; more builds than cores = slower).
pub fn places() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// A small machine-wide file, shared by EVERY user: `/tmp` on Unix, the user's temp folder on Windows (the
/// mutexes are per session there too, `Local\`). Space: one file per place and one per project, a few bytes.
pub(crate) fn shared_file(stem: &str) -> PathBuf {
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
pub(crate) fn write_shared(path: &Path, text: &str) {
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

/// THE TRINITY, rule 3: the waits for places of ONE admission: the first place released wakes it, whichever it is, never
/// longer than its limit. 🛑 NEVER the oldest build's place alone (2026-12-22: a short build that ended beside a long
/// one woke nobody, the waiter slept up to its limit with the room already free). One thread a watched place, kept
/// from one wait to the next (a place is never watched twice), not a timed lock: flock has no timeout, and one way
/// for the three systems. A thread still blocked in the kernel ends with the process: it holds nothing.
pub struct PlaceWatch {
    lock: String,
    watched: std::collections::HashSet<usize>,
    tx: std::sync::mpsc::Sender<(usize, Result<(), String>)>,
    rx: std::sync::mpsc::Receiver<(usize, Result<(), String>)>,
}

impl PlaceWatch {
    pub fn new(lock: &str) -> PlaceWatch {
        let (tx, rx) = std::sync::mpsc::channel();
        PlaceWatch { lock: lock.to_string(), watched: std::collections::HashSet::new(), tx, rx }
    }

    /// `Ok(true)` = one of `places` (or one watched before) was released; `Ok(false)` = the limit came first.
    pub fn wait_any_within(&mut self, places: impl IntoIterator<Item = usize>, limit: std::time::Duration) -> Result<bool, String> {
        for i in places {
            if self.watched.insert(i) {
                let (tx, name) = (self.tx.clone(), place_name(&self.lock, i));
                std::thread::spawn(move || {
                    let _ = tx.send((i, lock(&name).map(drop)));
                });
            }
        }
        let Ok((i, released)) = self.rx.recv_timeout(limit) else { return Ok(false) };
        self.watched.remove(&i);
        released.map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    /// THE TRINITY, rule 3: a wait for a place ends at its limit while the place stays held, and at once when the
    /// place is free. Sabotage seen red: `recv()` without the limit (the test then never ends: its runner cuts it).
    #[test]
    fn a_wait_for_a_place_ends_at_its_limit() {
        let lock = format!("forge-test-bounded-{}", std::process::id());
        let held = super::take_place(&lock, 0, 0, 1).unwrap().expect("a free place");
        let mut watch = super::PlaceWatch::new(&lock);
        let began = Instant::now();
        assert_eq!(watch.wait_any_within([held.index], Duration::from_millis(300)), Ok(false));
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        let i = held.index;
        drop(held);
        assert_eq!(watch.wait_any_within([i], Duration::from_secs(5)), Ok(true));
    }

    /// The YOUNGEST of two builds ends first: the waiter wakes then, the oldest still running. The youngest holds its
    /// place in ITS OWN thread, as a build in its own process does: a Windows mutex is recursive, one thread would take
    /// the same place twice (2026-12-23: this test was red for that, both « builds » on place 0).
    #[test]
    fn a_wait_for_a_place_ends_with_whichever_build_ends_first() {
        if super::places() < 2 {
            return;
        }
        let lock = format!("forge-test-any-{}", std::process::id());
        let oldest = super::take_place(&lock, 0, 0, 1).unwrap().expect("a first place");
        let ((taken, index), (end, ended)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let name = lock.clone();
        let youngest = std::thread::spawn(move || {
            let place = super::take_place(&name, 0, 0, 1).unwrap().expect("a second place");
            taken.send(place.index).unwrap();
            let _ = ended.recv();
        });
        let both = [oldest.index, index.recv().unwrap()];
        assert_ne!(both[0], both[1], "two builds, two places");
        let mut watch = super::PlaceWatch::new(&lock);
        assert_eq!(watch.wait_any_within(both, Duration::from_millis(100)), Ok(false), "both still hold");
        drop(end);
        youngest.join().unwrap();
        assert_eq!(watch.wait_any_within(both, Duration::from_secs(5)), Ok(true));
        assert_eq!(watch.wait_any_within([oldest.index], Duration::from_millis(100)), Ok(false), "the oldest still holds");
    }

    #[test]
    fn a_shared_file_keeps_letters_digits_and_dashes_only() {
        assert_eq!(super::file_stem("my-app 2/../x"), "my-app_2____x");
        assert!(super::shared_file("my-app").ends_with("forge-my-app"));
    }
}
