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

/// Does `claim` (`FORGE_LOCK_HELD`) name a place some live forge really holds? The KERNEL answers, whatever lock the
/// place belongs to: a project that carries its own settings has its own lock, or no machine file at all (2027-01-01:
/// its cargo, behind the wrapper, was refused by the very build that held the place).
pub fn place_is_held(claim: &str) -> bool {
    claim.rsplit_once("-slot-").is_some_and(|(_, i)| i.parse::<usize>().is_ok()) && matches!(try_lock(claim), Ok(None))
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
pub fn shared_file(stem: &str) -> PathBuf {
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

/// Removes the place notes and the lock files of the arbiter `lock`: for an arbiter that is over (a test's own), never the machine's.
pub fn forget_notes(lock: &str) {
    for i in 0..places() {
        let _ = std::fs::remove_file(place_note(lock, i));
        // Unix: a kernel lock is a FILE too (Windows' mutexes leave nothing). The public CI said it, 2026-12-23.
        #[cfg(unix)]
        for name in [place_name(lock, i), running_name(lock, i)] {
            let _ = std::fs::remove_file(unix_lock_path(&name));
        }
    }
    #[cfg(unix)]
    let _ = std::fs::remove_file(unix_lock_path(lock));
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
    /// Held while the build RUNS (`running_name`), let go while it waits at the memory door: what the others wait on.
    /// ⚠️ Declared BEFORE `_lock` (dropped first): a watcher then finds the place itself free or about to be.
    runs: Option<MachineLock>,
    _lock: MachineLock,
}

/// Kernel object name of « the build at place `i` really runs ».
fn running_name(lock: &str, i: usize) -> String {
    format!("{}-running", place_name(lock, i))
}

impl Place {
    /// THE TRINITY, rule 3 (2026-12-20): a build that WAITS holds nothing: nothing reserved, no job (`building` leaves it
    /// out), and the kernel wakes every build that waited for this one (`PlaceWatch`). Paid: a build waiting at the
    /// memory door kept 5 590 MB reserved 39 minutes, every other build waited behind it, nothing compiled. The note
    /// keeps its form: an older forge reads a build that reserves nothing. ⚠️ Called only by forge's `door_wait`.
    /// 🛑 The note is written BEFORE the lock is let go: a woken build must read that this one waits.
    pub fn waits(&mut self, lock: &str) {
        self.note(lock, 0, 0, 0);
        self.runs = None;
    }

    /// It runs (again): what it reserves, written in its note, read by every other build's arbiter.
    pub fn runs(&mut self, lock: &str, reserved_mb: u64, start_ram_mb: u64, jobs: u32) -> Result<(), String> {
        if self.runs.is_none() {
            // Free, or held for an instant by a watcher that has just woken.
            self.runs = Some(self::lock(&running_name(lock, self.index))?);
        }
        self.note(lock, reserved_mb, start_ram_mb, jobs);
        Ok(())
    }

    fn note(&self, lock: &str, reserved_mb: u64, start_ram_mb: u64, jobs: u32) {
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
    /// 0 = it waits at the memory door and runs nothing (`Place::waits`).
    pub jobs: u32,
    pub started: u64,
}

impl Running {
    /// Its line in `forge --status`.
    pub fn said(&self, now_ms: u64) -> String {
        match self.jobs {
            0 => format!("place {}: waits at the memory door, holds nothing", self.index),
            n => format!("place {}: {n} job(s), reserved {} MB, started {} s ago", self.index, self.reserved_mb, now_ms.saturating_sub(self.started) / 1000),
        }
    }
}

/// The builds of `run` that really run: one waiting at the memory door holds its place and nothing else, so nobody waits
/// for it, gives way to it or counts its memory (2026-12-19: a small build waited 45 min behind one that never started).
/// WARNING: a place whose note is not written yet counts as running (`running` gives it one job).
pub fn building(mut run: Vec<Running>) -> Vec<Running> {
    run.retain(|r| r.jobs > 0);
    run
}

/// Takes the first free place and writes its note. `None` = every place is held.
pub fn take_place(lock: &str, reserved_mb: u64, start_ram_mb: u64, jobs: u32) -> Result<Option<Place>, String> {
    for i in 0..places() {
        let name = place_name(lock, i);
        if let Some(l) = try_lock(&name)? {
            let mut place = Place { index: i, name, started: now_ms(), runs: None, _lock: l };
            place.runs(lock, reserved_mb, start_ram_mb, jobs)?;
            return Ok(Some(place));
        }
    }
    Ok(None)
}

/// The builds running now, except `own` (Windows mutexes are recursive: the owner would see its own place free).
pub fn running(lock: &str, own: Option<usize>) -> Vec<Running> {
    (0..places()).filter(|i| Some(*i) != own).filter_map(|i| held(lock, i)).collect()
}

/// The build that holds place `i`, or nothing when it is free.
fn held(lock: &str, i: usize) -> Option<Running> {
    let Ok(None) = try_lock(&place_name(lock, i)) else { return None };
    let text = std::fs::read_to_string(place_note(lock, i)).unwrap_or_default();
    let n: Vec<u64> = text.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    Some(match n[..] {
        [reserved_mb, start_ram_mb, started, jobs] => Running { index: i, reserved_mb, start_ram_mb, started, jobs: u32::try_from(jobs).unwrap_or(u32::MAX) },
        // Held but its note not written yet (or unreadable): counted, with nothing known reserved.
        _ => Running { index: i, reserved_mb: 0, start_ram_mb: 0, started: now_ms(), jobs: 1 },
    })
}

/// Blocks until the build at place `i` stops running: it ended, died, or went to wait at the memory door. An older forge
/// holds no `running_name` (its note still says jobs): its place itself is waited for.
fn wait_stops_running(lock: &str, i: usize) -> Result<(), String> {
    drop(self::lock(&running_name(lock, i))?);
    match held(lock, i) {
        Some(r) if r.jobs > 0 => wait_place(lock, i),
        _ => Ok(()),
    }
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
    watched: std::collections::HashSet<Watched>,
    tx: std::sync::mpsc::Sender<(Watched, Result<(), String>)>,
    rx: std::sync::mpsc::Receiver<(Watched, Result<(), String>)>,
}

/// A place, and whether its build RUNS: then it wakes the waiter as soon as it stops running; one that only waits at the
/// memory door wakes it when it gives its place back (every place can be held by builds that wait).
type Watched = (usize, bool);

impl PlaceWatch {
    pub fn new(lock: &str) -> PlaceWatch {
        let (tx, rx) = std::sync::mpsc::channel();
        PlaceWatch { lock: lock.to_string(), watched: std::collections::HashSet::new(), tx, rx }
    }

    /// `Ok(true)` = one of `run` (or one watched before) stopped running or gave its place back; `Ok(false)` = the limit
    /// came first.
    pub fn wait_any_within(&mut self, run: &[Running], limit: std::time::Duration) -> Result<bool, String> {
        for w in run.iter().map(|r| (r.index, r.jobs > 0)) {
            if self.watched.insert(w) {
                let (tx, lock) = (self.tx.clone(), self.lock.clone());
                std::thread::spawn(move || {
                    let _ = tx.send((w, if w.1 { wait_stops_running(&lock, w.0) } else { wait_place(&lock, w.0) }));
                });
            }
        }
        // The limit is reached: over, even with a wake already here (builds ending one after another never stretch it).
        if limit.is_zero() {
            return Ok(false);
        }
        let Ok((i, released)) = self.rx.recv_timeout(limit) else { return Ok(false) };
        self.watched.remove(&i);
        released.map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    /// A build seen running at place `i`.
    fn at(i: usize) -> Vec<super::Running> {
        vec![super::Running { index: i, reserved_mb: 0, start_ram_mb: 0, started: 0, jobs: 1 }]
    }

    /// A test's own arbiter: its notes go with it (2026-12-07: they piled up in the shared temp folder, run after run).
    struct Notes(String);
    impl Drop for Notes {
        fn drop(&mut self) {
            super::forget_notes(&self.0);
        }
    }

    /// Sabotages: a free place believed (an extra build let through); a held name that is no place believed.
    #[test]
    fn a_claim_is_believed_only_while_the_place_it_names_is_held() {
        let notes = Notes(format!("forge-test-claim-{}", std::process::id()));
        // Asked from another thread: a Windows mutex opens again for the thread that holds it.
        let believed = |claim: String| std::thread::spawn(move || super::place_is_held(&claim)).join().unwrap();
        let place = super::take_place(&notes.0, 0, 0, 1).unwrap().expect("a free place");
        let claim = super::place_name(&notes.0, place.index);
        assert!(believed(claim.clone()), "its holder lives");
        drop(place);
        // Bounded: a program a neighbour test starts holds a copy of the lock until its `exec`.
        let freed = (0..250).any(|_| !believed(claim.clone()) || { std::thread::sleep(Duration::from_millis(20)); false });
        assert!(freed, "a free place is a stale claim");
        let held = super::try_lock(&notes.0).unwrap().expect("a free lock");
        assert!(!believed(notes.0.clone()), "a held lock that is no place");
        drop(held);
    }

    #[test]
    fn an_arbiter_that_is_over_leaves_no_note() {
        let lock = format!("forge-test-notes-{}", std::process::id());
        let place = super::take_place(&lock, 0, 0, 1).unwrap().expect("a free place");
        let note = super::place_note(&lock, place.index);
        assert!(note.exists(), "a held place has its note");
        drop(place);
        super::forget_notes(&lock);
        assert!(!note.exists(), "{}", note.display());
        // Every file named after it, the lock files of Unix included.
        let left: Vec<_> = std::fs::read_dir(note.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains(&lock)).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// THE TRINITY, rule 3: a wait for a place ends at its limit while the place stays held, and at once when the
    /// place is free. Sabotage seen red: `recv()` without the limit (the test then never ends: its runner cuts it).
    #[test]
    fn a_wait_for_a_place_ends_at_its_limit() {
        let lock = format!("forge-test-bounded-{}", std::process::id());
        let _notes = Notes(lock.clone());
        let held = super::take_place(&lock, 0, 0, 1).unwrap().expect("a free place");
        let mut watch = super::PlaceWatch::new(&lock);
        let (run, began) = (at(held.index), Instant::now());
        assert_eq!(watch.wait_any_within(&run, Duration::from_millis(300)), Ok(false));
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        drop(held);
        std::thread::sleep(Duration::from_millis(200)); // the wake is there: a limit already reached still answers « over »
        assert_eq!(watch.wait_any_within(&run, Duration::ZERO), Ok(false));
        assert_eq!(watch.wait_any_within(&run, Duration::from_secs(5)), Ok(true));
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
        let _notes = Notes(lock.clone());
        let oldest = super::take_place(&lock, 0, 0, 1).unwrap().expect("a first place");
        let ((taken, index), (end, ended)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let name = lock.clone();
        let youngest = std::thread::spawn(move || {
            let place = super::take_place(&name, 0, 0, 1).unwrap().expect("a second place");
            taken.send(place.index).unwrap();
            let _ = ended.recv();
        });
        let young = index.recv().unwrap();
        assert_ne!(oldest.index, young, "two builds, two places");
        let both = [at(oldest.index), at(young)].concat();
        let mut watch = super::PlaceWatch::new(&lock);
        assert_eq!(watch.wait_any_within(&both, Duration::from_millis(100)), Ok(false), "both still hold");
        drop(end);
        youngest.join().unwrap();
        assert_eq!(watch.wait_any_within(&both, Duration::from_secs(5)), Ok(true));
        assert_eq!(watch.wait_any_within(&at(oldest.index), Duration::from_millis(100)), Ok(false), "the oldest still holds");
    }

    /// A build that goes to wait at the memory door wakes who waited for it and no longer counts as running; the one place
    /// it keeps is waited for only to be given back; running again, it counts again. Sabotages seen red: `runs` kept held
    /// (nobody wakes), `building` that keeps every place.
    #[test]
    fn a_build_that_waits_at_the_door_wakes_the_others_and_counts_for_nothing() {
        let lock = format!("forge-test-waits-{}", std::process::id());
        let _notes = Notes(lock.clone());
        let ((tell, told), (go, orders)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let name = lock.clone();
        let other = std::thread::spawn(move || {
            let mut place = super::take_place(&name, 500, 0, 2).unwrap().expect("a free place");
            tell.send(()).unwrap();
            orders.recv().unwrap();
            place.waits(&name);
            orders.recv().unwrap();
            place.runs(&name, 500, 0, 2).unwrap();
            tell.send(()).unwrap();
            let _ = orders.recv();
        });
        let short = Duration::from_millis(100);
        told.recv().unwrap();
        let run = super::running(&lock, None);
        assert_eq!(super::building(run.clone()).len(), 1);
        let mut watch = super::PlaceWatch::new(&lock);
        assert_eq!(watch.wait_any_within(&run, short), Ok(false), "it runs");
        go.send(()).unwrap();
        assert_eq!(watch.wait_any_within(&run, Duration::from_secs(5)), Ok(true), "it went to wait");
        let run = super::running(&lock, None);
        assert_eq!((run.len(), run[0].reserved_mb, super::building(run.clone()).len()), (1, 0, 0));
        assert_eq!(watch.wait_any_within(&run, short), Ok(false), "its place is still held: never a loop that spins");
        go.send(()).unwrap();
        told.recv().unwrap();
        assert_eq!(super::building(super::running(&lock, None)).len(), 1, "it runs again");
        drop(go);
        other.join().unwrap();
        assert_eq!(watch.wait_any_within(&run, Duration::from_secs(5)), Ok(true), "it ended");
    }

    #[test]
    fn status_says_a_waiting_build_holds_nothing() {
        let r = |jobs| super::Running { index: 3, reserved_mb: 500, start_ram_mb: 0, started: 1_000, jobs };
        assert_eq!(r(0).said(9_000), "place 3: waits at the memory door, holds nothing");
        assert_eq!(r(2).said(9_000), "place 3: 2 job(s), reserved 500 MB, started 8 s ago");
    }

    #[test]
    fn a_shared_file_keeps_letters_digits_and_dashes_only() {
        assert_eq!(super::file_stem("my-app 2/../x"), "my-app_2____x");
        assert!(super::shared_file("my-app").ends_with("forge-my-app"));
    }
}
