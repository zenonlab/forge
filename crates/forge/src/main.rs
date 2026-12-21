//! `forge [--conf <file>] <cargo arguments...>`: runs ONE cargo command for the project whose `forge.conf`
//! is found from the current folder upwards, under the machine-wide lock, with its build directory and
//! scratch files where the project declared them, watched against its floors and its budget.
//!   forge build --release -q -p x      any cargo command, arguments passed as they are
//!   forge --status                     the project's settings, what the machine has left, idle projects
//!   forge --print-target               the build directory alone (scripts run what they built from it)
//!   forge --hold-lock                  holds the machine lock until stdin closes (a build forge does not start)
//!   forge --install <binary> <folder>  copies the release binary in, the old one renamed aside, old copies removed
//! Exit codes: cargo's own; 4 refused; 5 over the size ceiling; 6 over budget; 7 cut under a floor.
//! This file only assembles: decisions in forge-decide, OS knowledge in forge-os, settings in forge-config.
#![forbid(unsafe_code)]

use forge_config::Settings;
use forge_decide::{CUT, Floors, Idle, OVER_BUDGET, OVER_CEILING, REFUSED, STAMP, CACHE_MARK};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Cut and give-back happen at most once a second (floors), the child's exit is noticed within 5 ms.
const WATCH_EVERY: Duration = Duration::from_secs(1);
/// Folders of the eviction root that are never a project's build directory.
const NEVER_EVICTED: &[&str] = &["tmp"];
/// The MB of the door lease of the idle build directories, next to them (`lease_build_dirs`).
const LEASE_FILE: &str = ".forge-lease";
/// The machine file's name beside the forge executable.
const MACHINE_FILE: &str = "forge-machine.conf";
/// Variable naming the lock forge holds for its child (`hand_down`): its value is the lock's name.
const LOCK_HELD: &str = "FORGE_LOCK_HELD";
/// Journal size cap: past it, the older half is dropped.
const JOURNAL_MAX: u64 = 256 * 1024;

/// The build runs (set right after `forge_os::start`, cleared when it gives way): a caller that ends then lets it
/// finish (its incremental work is kept); a caller that ends while forge WAITS ends forge (`caller_ended`).
static BUILDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CALLER_GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// ⚠️ NEVER keep waiting for a caller that is gone: the place and the door claim would block every other build
/// for nothing (07/12/2026, twice). Code 7 (cut); the kernel releases the place, the door drops the claim.
fn caller_ended() {
    CALLER_GONE.store(true, std::sync::atomic::Ordering::SeqCst);
    if !BUILDING.load(std::sync::atomic::Ordering::SeqCst) {
        say("CUT: the caller ended while this build waited: nobody waits for it, place and memory claim released");
        std::process::exit(7);
    }
}

fn say(s: &str) {
    eprintln!("forge: {s}");
}

/// The newest Rust source of the project under `dir` (`.rs`, `Cargo.toml`, `Cargo.lock`), hidden folders and
/// `target` skipped: what a release build must be younger than (`forge_decide::stale_install`).
fn newest_source(dir: &Path, ms: &dyn Fn(std::io::Result<std::fs::Metadata>) -> Option<u128>, newest: &mut Option<(u128, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if !name.starts_with('.') && name != "target" {
                newest_source(&path, ms, newest);
            }
        } else if name.ends_with(".rs") || name == "Cargo.toml" || name == "Cargo.lock" {
            if let Some(t) = ms(e.metadata()) {
                if newest.as_ref().is_none_or(|(n, _)| t > *n) {
                    *newest = Some((t, path.display().to_string()));
                }
            }
        }
    }
}

/// `forge --fill-machine <file>`: completes a machine file with the off value of every optional key it lacks
/// (`forge_config::fill_machine`, the ONE list), says which, refuses by name a missing required key. Written
/// whole aside then renamed: the RAM disk's service reads this file every minute, never a half-written one.
fn fill_machine_file(p: &Path) -> i32 {
    let text = match std::fs::read_to_string(p) {
        Ok(t) => t,
        Err(e) => {
            say(&format!("--fill-machine: {} unreadable: {e}", p.display()));
            return REFUSED;
        }
    };
    let (out, added) = match forge_config::fill_machine(&text) {
        Ok(x) => x,
        Err(e) => {
            say(&format!("--fill-machine: {}: {e}", p.display()));
            return REFUSED;
        }
    };
    if added.is_empty() {
        println!("{}: every key written", p.display());
        return 0;
    }
    let part = p.with_extension("conf.forge-part");
    if let Err(e) = std::fs::write(&part, out).and_then(|()| std::fs::rename(&part, p)) {
        say(&format!("--fill-machine: {} not written: {e}", p.display()));
        return REFUSED;
    }
    say(&format!("{}: {} added, each off", p.display(), added.join(", ")));
    0
}

/// `forge --install <binary> <folder>`: copies `<target>/release/<binary>` (exe suffix of this OS) into
/// `<folder>`, the installed one renamed aside first, then removes EVERY old copy the OS lets go of and
/// says which it kept (held by a running process). Born 2026-12-10: 7 copies piled up in a release folder,
/// each install was a hand rename. WARNING: never overwrite in place (Windows refuses a running exe).
fn install(s: &Settings, binary: &str, folder: &Path) -> i32 {
    let file = format!("{binary}{}", std::env::consts::EXE_SUFFIX);
    let built = Path::new(&s.target).join("release").join(&file);
    if !built.is_file() {
        say(&format!("--install: {} not built (forge build --release first)", built.display()));
        return REFUSED;
    }
    if !folder.is_dir() {
        say(&format!("--install: no folder {}", folder.display()));
        return REFUSED;
    }
    let ms = |m: std::io::Result<std::fs::Metadata>| m.and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis());
    let mut newest: Option<(u128, String)> = None;
    newest_source(Path::new("."), &ms, &mut newest);
    if let Some(why) = forge_decide::stale_install(ms(std::fs::metadata(&built)).unwrap_or(0), newest.as_ref().map(|(t, p)| (*t, p.as_str()))) {
        say(&format!("--install: {why}"));
        return REFUSED;
    }
    let dest = folder.join(&file);
    if dest.exists() {
        let tag = format!("{}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0), std::process::id());
        if let Err(e) = std::fs::rename(&dest, folder.join(forge_decide::aside_name(&file, &tag))) {
            say(&format!("--install: {} not renamed aside: {e}", dest.display()));
            return REFUSED;
        }
    }
    if let Err(e) = std::fs::copy(&built, &dest) {
        say(&format!("--install: copy to {} failed: {e}", dest.display()));
        return REFUSED;
    }
    // ⚠️ The machine file beside the binary is completed BY THE BINARY JUST INSTALLED (it knows its own keys,
    // the forge running this install may be older): binary and file change together, never one without the other.
    let machine = folder.join(MACHINE_FILE);
    if binary == "forge" && machine.is_file() {
        match std::process::Command::new(&dest).arg("--fill-machine").arg(&machine).status() {
            Ok(st) if st.success() => {}
            other => {
                say(&format!("--install: {} installed, but {} not completed ({other:?}): every build would be refused", dest.display(), machine.display()));
                return REFUSED;
            }
        }
    }
    let names: Vec<String> = std::fs::read_dir(folder)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let (mut removed, mut kept) = (0, Vec::new());
    for old in forge_decide::old_copies(&file, &names) {
        match std::fs::remove_file(folder.join(&old)) {
            Ok(()) => removed += 1,
            Err(e) => kept.push(format!("{old} ({e})")),
        }
    }
    println!("forge: installed {}; {removed} old cop(ies) removed", dest.display());
    if !kept.is_empty() {
        println!("forge: kept, still held: {}", kept.join(", "));
    }
    refresh_mirrors(folder, &file, &dest)
}

/// Every mirror declared beside the install (`forge_decide::MIRRORS_FILE`) that keeps `file` ends with the same bytes
/// as `dest`: refreshed by its own command when it differs, checked again after. 2026-12-20: the service's protected
/// copy of forge stayed stale until a hand-run reinstall; its event log said so and nobody read it.
/// WARNING: never skip the check after the refresh (a refresh that fails quietly is the same silence).
fn refresh_mirrors(folder: &Path, file: &str, dest: &Path) -> i32 {
    let listed = folder.join(forge_decide::MIRRORS_FILE);
    let Ok(text) = std::fs::read_to_string(&listed) else { return 0 };
    let mirrors = match forge_decide::parse_mirrors(&text) {
        Ok(m) => m,
        Err(e) => {
            say(&format!("--install: {e} ({})", listed.display()));
            return REFUSED;
        }
    };
    let mine = std::fs::read(dest).unwrap_or_default();
    for m in mirrors {
        let copy = Path::new(&m.folder).join(file);
        let same = || std::fs::read(&copy).is_ok_and(|b| b == mine);
        let mut refreshed = false;
        while let Some(run) = forge_decide::mirror_step(copy.is_file(), same(), refreshed) {
            if !run {
                say(&format!("--install: MIRROR STALE: {} differs from {} after its refresh ({})", copy.display(), dest.display(), listed.display()));
                return REFUSED;
            }
            println!("forge: refreshing the mirror {} ({} {})", copy.display(), m.program, m.args.join(" "));
            let st = std::process::Command::new(&m.program).args(&m.args).stdin(std::process::Stdio::null()).status();
            if !st.as_ref().is_ok_and(|s| s.success()) {
                say(&format!("--install: the refresh of {} failed ({st:?})", copy.display()));
            }
            refreshed = true;
        }
    }
    0
}

fn find_conf(start: &Path) -> Option<PathBuf> {
    start.ancestors().map(|d| d.join("forge.conf")).find(|p| p.is_file())
}

/// The machine file's text, or `(empty, Some(where it was looked for))` when absent.
fn machine_file() -> Result<(String, Option<String>), String> {
    let machine_path = std::env::var_os("FORGE_MACHINE_CONF").map(PathBuf::from).or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(MACHINE_FILE))));
    Ok(match &machine_path {
        Some(p) if p.is_file() => (std::fs::read_to_string(p).map_err(|e| format!("REFUSED: {} unreadable ({e})", p.display()))?, None),
        p => (String::new(), Some(p.as_ref().map_or_else(|| MACHINE_FILE.to_string(), |p| p.display().to_string()))),
    })
}

/// `forge --hold-lock`: takes the machine lock (waiting for it), prints `HELD <jobs>`, keeps it until its standard
/// input closes, then releases it. For a build forge does not start itself: WSL's cargo wrapper
/// (tools/wsl-cargo-lock.sh) runs it as a coprocess, so the lock dies with the wrapper, even killed.
/// ⚠️ LOCK HANDED DOWN: when FORGE_LOCK_HELD names this lock, a forge up the tree holds it for this build;
/// waiting would DEADLOCK on our own parent. The claim is believed only while the lock is really held: a
/// free lock means a stale claim, and it is taken as usual. Prints `HELD (by forge)` then.
fn hold_lock() -> i32 {
    let (machine, absent) = match machine_file() {
        Ok(m) => m,
        Err(e) => {
            say(&e);
            return REFUSED;
        }
    };
    if let Some(p) = absent {
        say(&format!("REFUSED: no machine file: write {p} (README, Settings) or set FORGE_MACHINE_CONF"));
        return REFUSED;
    }
    let name = match forge_config::machine_lock(&machine, &|k| std::env::var(k).ok()) {
        Ok(n) => n,
        Err(e) => {
            say(&e);
            return REFUSED;
        }
    };
    // A claim is believed ONLY when it names a place of this lock that is really held (a forge parent).
    let claimed = std::env::var(LOCK_HELD).is_ok_and(|v| v.strip_prefix(name.as_str()).and_then(|r| r.strip_prefix("-slot-")).is_some_and(|i| i.parse::<usize>().is_ok()) && matches!(forge_os::try_lock(&v), Ok(None)));
    let place = if claimed {
        None
    } else {
        // A cargo forge did not start: its need is unknown, so it runs ALONE (never beside another build).
        match admission(&name, None, 0, Path::new("."), u32::MAX) {
            Ok(a) => Some(a),
            Err(e) => {
                say(&e);
                return forge_decide::door_exit(&e, forge_os::GAVE_UP);
            }
        }
    };
    // `HELD <jobs>`: the jobs the ARBITER gives this cargo (the wrapper runs it with them, never a number fixed
    // at install). `HELD (by forge)`: the forge up the tree already handed its CARGO_BUILD_JOBS down.
    match &place {
        Some(a) => println!("HELD {}", a.jobs),
        None => println!("HELD (by forge)"),
    }
    use std::io::{Read, Write};
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    drop(place);
    0
}

/// A build admitted by the arbiter: its place (released when dropped or at death), its cargo jobs, RAM
/// available when it started, and whether it started alone.
struct Admitted {
    place: forge_os::Place,
    jobs: u32,
    start_ram: Option<u64>,
    alone: bool,
    /// The memory ceiling asked of the door, (min, max) MB (forge_decide::ceiling).
    ceiling: (u64, u64),
    /// What the arbiter reserved for it (MB): written back on its place once the door admits it (`door_wait`).
    reserved: u64,
}

/// THE TRINITY, rule 3 (2026-12-20): the ONE way a build waits at the memory door. While it waits its place reserves
/// NOTHING, so a build that fits starts beside it (paid 2026-12-07, 12-19, 12-20: a waiting build kept up to 5 590 MB
/// reserved 18 min, 45 min, 39 min, every other build waited behind it with no cargo running). Once admitted, three
/// earlier decisions are kept, each by name (read from their commits before this change):
/// - 18bb2c0 « the youngest gives way »: `started` becomes the moment it really starts, never when it queued;
/// - 12/12 crowded need: `alone` is read AGAIN, so a build that others joined while it waited measures « crowded »
///   (provisional), never a false lone need written as a floor;
/// - 18bb2c0 `still_reserved`: its reservation and the RAM left are written back as of now.
/// ⚠️ NEVER call `forge_os::start` with `wait: true` anywhere else (test `a_build_waits_at_the_door_only_through_door_wait`).
#[allow(clippy::too_many_arguments)]
fn door_wait(s: &Settings, adm: &mut Admitted, job: &str, beside: u64, needs: &[&str], program: &str, args: &[String], work: &Path, env: &[(&str, String)], wsl_unit: Option<&str>, waited: &mut Duration) -> Result<(std::process::Child, forge_os::TreeGuard), String> {
    adm.place.reserve(&s.lock, 0, 0, adm.jobs);
    let at_door = Instant::now();
    let r = forge_os::start(job, adm.ceiling, beside, s.priority, true, adm.jobs, needs, program, args, work, env, wsl_unit);
    *waited += at_door.elapsed();
    let ram = forge_os::memory_left(forge_os::reading(work));
    adm.place.started = forge_os::now_ms();
    adm.place.reserve(&s.lock, adm.reserved, ram.unwrap_or(0), adm.jobs);
    adm.start_ram = ram;
    adm.alone = forge_os::running(&s.lock, Some(adm.place.index)).is_empty();
    r
}

/// What the running builds reserved and have not taken yet (MB): each is deemed to have taken what RAM fell
/// since it started (an estimate; the pressure watch corrects any error by making the youngest give way).
fn still_reserved(run: &[forge_os::Running], ram: u64) -> u64 {
    run.iter().map(|r| r.reserved_mb.saturating_sub(r.start_ram_mb.saturating_sub(ram))).sum()
}

/// The ONE arbiter of the machine: under the machine lock (held only for the decision, a few ms), reads RAM
/// available and the running builds, and admits this build with as many jobs as fit (`cap` at most), or
/// waits for the OLDEST running build to end: the kernel wakes the waiter, never a timer.
/// ⚠️ NEVER decide outside the machine lock: two builds reading the same free RAM would both take it.
fn admission(lock: &str, project: Option<&str>, reserve_mb: u64, dir: &Path, cap: u32) -> Result<Admitted, String> {
    let cores = u32::try_from(forge_os::places()).unwrap_or(u32::MAX);
    let mut told = false;
    let mut declared: Option<forge_os::admit::Waiting> = None;
    // THE TRINITY, rule 3: this wait has the machine's ONE limit (the door's `wait-limit-s`), never its own.
    let (began, limit_s) = (Instant::now(), forge_os::wait_limit_s());
    loop {
        let arbiter = forge_os::lock(lock)?;
        let ram = forge_os::memory_left(forge_os::reading(dir));
        let run = forge_os::running(lock, None);
        let need = ram.and(project.and_then(forge_os::need_now));
        let room = ram.map_or(0, |r| forge_decide::room(r, reserve_mb, still_reserved(&run, r), forge_os::door_promised_mb()));
        if let forge_decide::Admit::Start { jobs } = forge_decide::admit(room, run.len(), need, cores) {
            let jobs = jobs.min(cap.max(1));
            // Unmeasured: it reserves ALL the room (nothing starts beside it until it is measured).
            let reserved = need.map_or(room, |n| n.reserve(jobs));
            if let Some(place) = forge_os::take_place(lock, reserved, ram.unwrap_or(0), jobs)? {
                drop(arbiter);
                return Ok(Admitted { place, jobs, start_ram: ram, alone: run.is_empty(), ceiling: forge_decide::ceiling(need, reserved, room), reserved });
            }
        }
        drop(arbiter);
        let Some(oldest) = run.iter().min_by_key(|r| r.started).map(|r| r.index) else { continue };
        if !told {
            // 🛑 This wait is declared in the caller's wait report (admit's ONE writer, closed when this function
            // returns): a bench takes it off its limit (2026-12-20: a bench step cut at 60 s, its build green).
            declared.get_or_insert_with(|| forge_os::admit::waiting("arbiter"));
            say(&format!("waiting for room: {} build(s) running, {room} MB free beside them, this build needs {}", run.len(), need.map_or("an unmeasured amount".into(), |n| format!("{} MB a job, {} MB at most", n.per_job_mb, n.whole_mb))));
            told = true;
        }
        // ⚠️ NEVER `wait_place` here (no limit): the waiter gives up, holding nothing (no place taken yet).
        let left = Duration::from_millis(forge_os::until_limit_ms(limit_s, began.elapsed().as_millis()));
        if left.is_zero() || !forge_os::wait_place_within(lock, oldest, left)? {
            return Err(format!("{}{} s of waiting for room (wait-limit-s: never an endless wait): {} build(s) running, {room} MB free beside them", forge_os::GAVE_UP, began.elapsed().as_secs(), run.len()));
        }
    }
}

fn load(args: &mut Vec<String>) -> Result<(PathBuf, Settings), String> {
    let conf = match args.iter().position(|a| a == "--conf") {
        Some(i) if i + 1 < args.len() => {
            let p = PathBuf::from(args.remove(i + 1));
            args.remove(i);
            p
        }
        Some(_) => return Err("REFUSED: --conf needs a file".into()),
        None => {
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            find_conf(&cwd).ok_or_else(|| format!("REFUSED: no forge.conf in {} or above", cwd.display()))?
        }
    };
    let text = std::fs::read_to_string(&conf).map_err(|e| format!("REFUSED: {} unreadable ({e})", conf.display()))?;
    // The machine file: FORGE_MACHINE_CONF, else beside the forge executable. Absent = the project carries
    // every key itself (a machine without one is legal; a project then refuses on the first key it lacks).
    let (machine, absent) = machine_file()?;
    // ⚠️ A refusal on a missing key MUST name the absent machine file: on a new machine that file is the
    // real cause, and "forge.conf lacks ceiling-mb" alone sends the reader to the wrong file.
    let tell = |e: String| match &absent {
        Some(p) => format!("{e} [no machine file: write {p} (keys: README, Settings) or set FORGE_MACHINE_CONF]"),
        None => e,
    };
    let s = forge_config::parse(&text, &machine, &|k| std::env::var(k).ok()).map_err(tell)?;
    // ⚠️ A linked git worktree (its `.git` is a FILE) builds under its own name, never its main checkout's
    // (forge_config::worktree_name says why). The env name, when set, wins as for every key.
    let git_entry = |a: &Path| { let g = a.join(".git"); g.exists().then(|| g.is_file()) };
    let linked = conf.parent().and_then(|d| forge_config::linked_worktree(d, &git_entry));
    let s = match forge_config::checkout_name(&s.name, linked.as_deref(), std::env::var("FORGE_NAME").ok().as_deref()) {
        Some(own) => {
            forge_config::parse_named(&text, &machine, &|k| std::env::var(k).ok(), &own).map_err(tell)?
        }
        None => s,
    };
    Ok((conf, s))
}

fn floors(s: &Settings) -> Floors {
    Floors { disk_mb: s.floor_disk_mb, ram_mb: s.floor_ram_mb, commit_mb: s.floor_commit_mb }
}

/// Idle build directories of the other projects under the eviction root.
fn idle(root: &Path) -> Vec<Idle> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        // An evicted directory keeps its marker (spec/Building.tla): nothing left in it, never listed again.
        .filter(|e| !forge_os::only_marker(&e.path()))
        .map(|e| {
            let p = e.path();
            let last = forge_os::mtime(&p.join(STAMP)).or_else(|| forge_os::mtime(&p)).unwrap_or(0);
            Idle { name: e.file_name().to_string_lossy().into_owned(), last_built: last }
        })
        .collect()
}

/// 🛑 THE ONE WAY a build directory leaves the build drive (both evictions call it, nothing else deletes one):
/// under its marker's lock, it is first PARKED when the machine has a park (operator, 2026-12-20: « every time
/// it empties, it lands on the SSD, and it never rewrites what is already there »), then removed. A park that
/// fails never blocks the eviction (memory comes first): it is said, and the project rebuilds.
fn evict_one(s: &Settings, root: &Path, name: &str) -> (Result<Option<u64>, String>, Option<String>) {
    let mut said = None;
    let r = forge_os::remove_tree_with(&root.join(name), &mut |dir| {
        said = s.park.as_deref().map(|park| park_one(Path::new(park), dir, name, s.park_max_mb));
    });
    (r, said)
}

/// Parks `dir` as `<park>/<name>` (only what changed written), marks when and how big, then keeps the whole
/// park under `park-max-mb` (oldest parked leave first, never this one).
fn park_one(park: &Path, dir: &Path, name: &str, max_mb: u64) -> String {
    let t0 = Instant::now();
    let to = park.join(name);
    let d = match forge_os::sync_tree(dir, &to, &|r| forge_decide::park_leaves_out(r)) {
        Ok(d) => d,
        Err(e) => return format!("could not park {name} (evicted anyway, it rebuilds): {e}"),
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // ⚠️ Without its mark a park is never restored nor counted under the ceiling: a mark that fails is SAID.
    let mark = to.join(forge_decide::PARK_MARK);
    if let Err(e) = std::fs::write(&mark, format!("{now} {}\n", d.kept)) {
        return format!("could not mark the park of {name} (evicted anyway, it rebuilds): {} ({e})", mark.display());
    }
    forge_os::same_owner(dir, &mark);
    let parked: Vec<forge_decide::Parked> = std::fs::read_dir(park)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let mark = std::fs::read_to_string(e.path().join(forge_decide::PARK_MARK)).ok()?;
                    let (at, bytes) = forge_decide::park_mark(&mark)?;
                    Some(forge_decide::Parked { name: e.file_name().to_string_lossy().into_owned(), bytes, parked_at: at })
                })
                .collect()
        })
        .unwrap_or_default();
    let gone: Vec<String> = forge_decide::park_trim(parked, max_mb, name).into_iter().filter(|n| std::fs::remove_dir_all(park.join(n)).is_ok()).collect();
    format!(
        "parked {name}: {} files ({} MB) written, {} deleted, {} MB kept, {} ms{}",
        d.files,
        d.bytes / (1024 * 1024),
        d.deleted,
        d.kept / (1024 * 1024),
        t0.elapsed().as_millis(),
        if gone.is_empty() { String::new() } else { format!("; park over {max_mb} MB: removed {}", gone.join(", ")) }
    )
}

/// Evicts idle projects, oldest first, until no floor is crossed. Returns what it did (journal, message).
fn evict_until_clear(s: &Settings, target: &Path) -> Vec<String> {
    let Some(root) = s.evict_root.as_deref().map(PathBuf::from) else { return Vec::new() };
    let own = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut done = Vec::new();
    for name in forge_decide::eviction_order(idle(&root), &own, NEVER_EVICTED) {
        if forge_decide::crossed(forge_os::reading(target), floors(s)).is_none() {
            break;
        }
        let (r, parked) = evict_one(s, &root, &name);
        done.extend(parked);
        match r {
            Ok(Some(b)) => done.push(format!("evicted idle {name} ({} MB)", b / (1024 * 1024))),
            Ok(None) => done.push(format!("kept {name}: a build holds it")),
            Err(e) => done.push(format!("could not evict {name}: {e}")),
        }
    }
    done
}

/// (What it does goes to stderr, the journal; "nothing to do" to stdout, which a watcher drops.)
/// `forge --evict-idle`: the machine's memory watcher (Windows: the disque-ram service; Linux: the
/// forge-evict-idle unit) gives room back with NO build running, under the same rule a build follows:
/// floors of the machine file, oldest idle first, never `tmp`, never a directory a build holds.
/// ⚠️ This is the ONLY evictor outside a build: a watcher that deletes build directories itself would copy
/// the lock rule and drift (13/12/2026: the service had its own copy, Linux had none).
fn evict_idle(all: bool) -> i32 {
    let s = match machine_file().and_then(|(machine, absent)| match absent {
        Some(p) => Err(format!("REFUSED: --evict-idle reads the machine file and there is none: write {p} or set FORGE_MACHINE_CONF")),
        None => forge_config::machine_settings(&machine, &|k| std::env::var(k).ok()),
    }) {
        Ok(s) => s,
        Err(e) => {
            say(&e);
            return REFUSED;
        }
    };
    let Some(root) = s.evict_root.as_deref().map(PathBuf::from) else {
        println!("evict-root none: this machine never evicts");
        return 0;
    };
    if !root.is_dir() {
        println!("no {}: nothing to evict", root.display());
        return 0;
    }
    // `--evict-idle all` = the RELEASE of the door lease (a waiting request asked its room): every idle directory
    // goes, floors or not; a directory a build holds never.
    if all {
        for name in forge_decide::eviction_order(idle(&root), "", NEVER_EVICTED) {
            let (r, parked) = evict_one(&s, &root, &name);
            if let Some(p) = parked {
                say(&p);
            }
            match r {
                Ok(Some(b)) => say(&format!("released idle {name} ({} MB) to the memory door", b / (1024 * 1024))),
                Ok(None) => say(&format!("kept {name}: a build holds it")),
                Err(e) => {
                    say(&format!("could not release {name}: {e}"));
                    return 1;
                }
            }
        }
        return 0;
    }
    match forge_decide::crossed(forge_os::reading(&root), floors(&s)) {
        None => println!("floors clear: nothing evicted"),
        Some(c) => {
            say(&format!("under a floor: {c}"));
            for l in evict_until_clear(&s, &root) {
                say(&l);
            }
            if let Some(c) = forge_decide::crossed(forge_os::reading(&root), floors(&s)) {
                say(&format!("still under a floor ({c}): nothing idle left to evict"));
            }
        }
    }
    lease_build_dirs(&root)
}

/// 🛑 EVERYTHING THROUGH THE DOOR (operator, 2026-12-19): the idle build directories hold memory (R: is RAM, Linux's
/// /dev/shm too) the door could not give back: a request waited hours while 3.9 GB slept there. They are ONE lease
/// of the door (`forge_decide::BUILD_DIRS_LEASE`), kept by `admit hold --stops-when-idle`: any waiting request makes it
/// run its release, `forge --evict-idle all`. Re-declared here every minute when the size moved (`lease_step`).
/// NEVER a second keeper: the old one ends before a new one starts. The MB of the lease live next to the directories
/// (`LEASE_FILE`), trusted only while the door's ledger shows the lease alive.
fn lease_build_dirs(root: &Path) -> i32 {
    let names = forge_decide::eviction_order(idle(root), "", NEVER_EVICTED);
    let idle_mb: u64 = names.iter().map(|n| forge_os::tree_bytes(&root.join(n), &|_| false)).sum::<u64>() / (1024 * 1024);
    let live = forge_os::door_pids(forge_decide::BUILD_DIRS_LEASE);
    let state = root.join(LEASE_FILE);
    let held = if live.is_empty() { None } else { std::fs::read_to_string(&state).ok().and_then(|t| t.trim().parse::<u64>().ok()).or(Some(0)) };
    let step = forge_decide::lease_step(held, idle_mb);
    if step == forge_decide::LeaseStep::Keep {
        return 0;
    }
    for pid in &live {
        forge_os::end_process(*pid);
    }
    let _ = std::fs::remove_file(&state);
    let forge_decide::LeaseStep::Declare(mb) = step else {
        say("idle build directories: nothing left to lease, lease ended");
        return 0;
    };
    let Some(admit) = forge_os::admit_program() else {
        say("REFUSED: admit is neither next to forge nor on the PATH: the idle build directories are not leased to the memory door");
        return REFUSED;
    };
    let Ok(me) = std::env::current_exe() else {
        say("REFUSED: cannot find forge itself for the lease's release");
        return REFUSED;
    };
    let words: Vec<String> = [admit.to_string_lossy().as_ref(), "hold", "--name", forge_decide::BUILD_DIRS_LEASE, "--mb", &mb.to_string(), "--stops-when-idle", "--", me.to_string_lossy().as_ref(), "--evict-idle", "all"]
        .iter()
        .map(|w| w.to_string())
        .collect();
    match forge_os::start_outliving(&words, "forge-build-dirs-lease") {
        Ok(_) => {
            let _ = std::fs::write(&state, mb.to_string());
            say(&format!("idle build directories leased to the memory door: {mb} MB"));
            0
        }
        Err(e) => {
            say(&format!("REFUSED: lease of the idle build directories not started: {e}"));
            REFUSED
        }
    }
}

/// `make-room` commands in order, measuring after each: (any ran, floors clear at the end).
fn make_room(s: &Settings, work: &Path, target: &Path) -> (bool, bool) {
    let f = floors(s);
    let ran = make_room_while(s, work, &|| forge_decide::crossed(forge_os::reading(target), f).is_some());
    (ran, forge_decide::crossed(forge_os::reading(target), f).is_none())
}

/// `make-room` commands in order while `short()` still holds, measured before each: any ran.
fn make_room_while(s: &Settings, work: &Path, short: &dyn Fn() -> bool) -> bool {
    let mut ran = false;
    let mut declared: Option<forge_os::admit::Waiting> = None;
    for cmd in &s.make_room {
        if !short() {
            break;
        }
        // 🛑 Making room is waiting for room: declared in the caller's wait report (see `admission`).
        declared.get_or_insert_with(|| forge_os::admit::waiting("make-room"));
        ran = true;
        let m = match forge_os::run(cmd, work) {
            Ok(c) => format!("make-room: {} => {c}", cmd.join(" ")),
            Err(e) => format!("make-room: {} => {e}", cmd.join(" ")),
        };
        say(&m);
        journal(s, &m);
    }
    ran
}

fn cache_fingerprint(work: &Path) -> String {
    let read = |p: &Path| std::fs::read(p).unwrap_or_default();
    let mut parts: Vec<Vec<u8>> = vec![read(&work.join("Cargo.lock")), read(&work.join(".cargo").join("config.toml")), forge_os::rustc_version().into_bytes()];
    for k in ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"] {
        parts.push(std::env::var(k).unwrap_or_default().into_bytes());
    }
    // Every manifest of the workspace (dependencies and profiles live there).
    fn manifests(d: &Path, out: &mut Vec<PathBuf>, depth: u32) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name();
            if p.is_dir() && depth < 4 && name != "target" && name != ".git" && name != "node_modules" {
                manifests(&p, out, depth + 1);
            } else if name == "Cargo.toml" {
                out.push(p);
            }
        }
    }
    let mut m = Vec::new();
    manifests(work, &mut m, 0);
    m.sort();
    for p in m {
        parts.push(read(&p));
    }
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    forge_decide::fingerprint(&refs)
}

fn journal(s: &Settings, line: &str) {
    let Some(dir) = Path::new(&s.target).parent() else { return };
    let p = dir.join("forge.journal");
    if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) > JOURNAL_MAX {
        let t = std::fs::read_to_string(&p).unwrap_or_default();
        let half: String = t.lines().skip(t.lines().count() / 2).map(|l| format!("{l}\n")).collect();
        let _ = std::fs::write(&p, half);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {} {line}", forge_os::now(), s.name);
    }
}

fn status(conf: &Path, s: &Settings) -> i32 {
    let r = forge_os::reading(Path::new(&s.target));
    println!("project {} ({})", s.name, conf.display());
    println!("target {} | temp {} | lock {} | budget {} s", s.target, s.temp, s.lock, s.budget_s);
    println!("left: drive {:?} MB, RAM {:?} MB, commit {:?} MB | floors {}/{}/{}", r.disk_mb, r.ram_mb, r.commit_mb, s.floor_disk_mb, s.floor_ram_mb, s.floor_commit_mb);
    if let Some(root) = s.evict_root.as_deref() {
        let mut i = idle(Path::new(root));
        i.sort_by_key(|x| x.last_built);
        for x in i {
            println!("  {} last built {} s ago", x.name, forge_os::now().saturating_sub(x.last_built));
        }
    }
    println!("need on this machine: {}", forge_os::read_need(&s.name).map_or("not measured yet (builds alone)".into(), |n| format!("{} MB a job, {} MB at most", n.per_job_mb, n.whole_mb)));
    let run = forge_os::running(&s.lock, None);
    println!("{} build(s) running (at most {}, one per core)", run.len(), forge_os::places());
    for r in run {
        println!("  place {}: {} job(s), reserved {} MB, started {} s ago", r.index, r.jobs, r.reserved_mb, forge_os::now_ms().saturating_sub(r.started) / 1000);
    }
    0
}

fn build(conf: &Path, s: &Settings, cargo_args: &[String]) -> i32 {
    let build_began = std::time::SystemTime::now();
    let base = conf.parent().unwrap_or(Path::new("."));
    let work = base.join(&s.workdir);
    let target = PathBuf::from(&s.target);
    let temp = PathBuf::from(&s.temp);
    // The newest source at the start: a later build that rebuilds with no newer source says why (operator 2026-12-20).
    let ms = |m: std::io::Result<std::fs::Metadata>| m.and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis());
    let mut newest_at_start: Option<(u128, String)> = None;
    newest_source(&work, &ms, &mut newest_at_start);
    let key = forge_decide::build_key(cargo_args);
    // A RAM disk not mounted (machine just started, or the OS took it away under memory exhaustion) is brought
    // back by the machine's own command (`bring-drive`), then checked again; never a build that would create
    // the folders elsewhere. WARNING: NEVER bring it back while memory is short: the OS removed it to give
    // that memory back (06/12/2026, Windows "virtual memory low"), and the build would take it again anyway.
    let missing = || target.ancestors().last().filter(|d| !d.as_os_str().is_empty() && !d.exists()).map(Path::to_path_buf);
    if let Some(drive) = missing() {
        let short = forge_decide::crossed(forge_os::reading(&work), forge_decide::Floors { disk_mb: 0, ..floors(s) });
        match (&s.bring_drive, short) {
            (Some(_), Some(c)) => {
                say(&format!("REFUSED: drive {} of {} does not exist, not brought back while memory is short ({c})", drive.display(), target.display()));
                return REFUSED;
            }
            (Some(cmd), None) => {
                let m = match forge_os::run(cmd, &work) {
                    Ok(c) => format!("bring-drive: {} => {c}", cmd.join(" ")),
                    Err(e) => format!("bring-drive: {} => {e}", cmd.join(" ")),
                };
                say(&m);
                if missing().is_some() {
                    say(&format!("REFUSED: drive {} of {} still does not exist after bring-drive", drive.display(), target.display()));
                    return REFUSED;
                }
                journal(s, &m);
            }
            (None, _) => {
                say(&format!("REFUSED: drive {} of {} does not exist", drive.display(), target.display()));
                return REFUSED;
            }
        }
    }
    if let Err(e) = std::fs::create_dir_all(&target) {
        say(&format!("REFUSED: cannot create {} ({e})", target.display()));
        return REFUSED;
    }
    // ⚠️ Held for the WHOLE build (dropped at the end of this function): no evictor deletes this directory meanwhile.
    let _building = match forge_os::hold_building(&target) {
        Ok(b) => b,
        Err(e) => {
            say(&e);
            return REFUSED;
        }
    };
    // 🛑 spec/Building.tla, BuildingTempFirst.cfg: what the build needs inside its directory is created only once it
    // HOLDS it; created before, an evictor holding the marker meanwhile deletes it (the link then fails, 05/12).
    if let Err(e) = std::fs::create_dir_all(&temp) {
        say(&format!("REFUSED: cannot create {} ({e})", temp.display()));
        return REFUSED;
    }
    forge_os::on_caller_end(caller_ended);
    let mut adm = match admission(&s.lock, Some(&s.name), s.floor_ram_mb, &target, u32::MAX) {
        Ok(a) => a,
        Err(e) => {
            say(&e);
            return forge_decide::door_exit(&e, forge_os::GAVE_UP);
        }
    };
    let f = floors(s);
    let blind = forge_decide::blind(forge_os::reading(&target), f);
    if !blind.is_empty() {
        say(&format!("this OS cannot read {}: not watched on this machine", blind.join(", ")));
    }
    if forge_decide::crossed(forge_os::reading(&target), f).is_some() {
        for l in evict_until_clear(s, &target) {
            say(&l);
            journal(s, &l);
        }
        make_room(s, &work, &target);
        if let Some(c) = forge_decide::crossed(forge_os::reading(&target), f) {
            say(&format!("REFUSED: {c}, nothing idle left to evict{}", if s.make_room.is_empty() { "" } else { " and make-room did not clear it" }));
            journal(s, &format!("refused: {c}"));
            return REFUSED;
        }
    }
    // ⚠️ « Empty » = no artifact: this build's own temp folder and lock marker are already in it (created just
    // above), so a plain « no entry » test was never true and nothing was ever restored (found 2026-12-20).
    let empty = forge_os::list_tree(&target, &|r| forge_decide::park_leaves_out(r)).is_empty();
    // PARK first: the whole build directory as it was evicted (only what changed was written there).
    let parked = s.park.as_deref().map(|p| Path::new(p).join(&s.name)).filter(|p| empty && p.join(forge_decide::PARK_MARK).is_file());
    if let Some(from) = &parked {
        let t0 = Instant::now();
        match forge_os::copy_tree(from, &target, &|r| forge_decide::park_leaves_out(r)) {
            Ok(b) => say(&format!("parked build directory restored ({} MB, {} ms)", b / (1024 * 1024), t0.elapsed().as_millis())),
            Err(e) => say(&format!("parked build directory not restored (cargo rebuilds): {e}")),
        }
    }
    // Library cache: restored ONLY into an empty build directory.
    let fp = s.cache.as_ref().map(|_| cache_fingerprint(&work));
    if let (Some(cache), Some(fp)) = (s.cache.as_deref(), fp.as_deref()) {
        let cache = Path::new(cache);
        if empty && parked.is_none() && cache.join(CACHE_MARK).is_file() {
            let t0 = Instant::now();
            match forge_os::copy_tree(cache, &target, &|r| forge_decide::cache_leaves_out(r)) {
                Ok(b) => say(&format!("library cache restored ({} MB, {} ms){}", b / (1024 * 1024), t0.elapsed().as_millis(), if std::fs::read_to_string(cache.join(CACHE_MARK)).unwrap_or_default().trim() == fp { "" } else { ", made under other dependencies: cargo rebuilds what changed" })),
                Err(e) => say(&format!("library cache not restored: {e}")),
            }
        }
    }
    let tmp = temp.to_string_lossy().into_owned();
    let report = temp.join("forge-report");
    let (program, args): (&str, Vec<String>) = match &s.runner {
        Some(r) => (r[0].as_str(), r[1..].iter().chain(cargo_args).cloned().collect()),
        // 🛑 forge's temp handed to cargo ON ITS COMMAND LINE, never only by the environment: a user cargo config
        // `[env]` with force = true beat it in silence (17/12/2026, forge_decide::with_owned_env). A runner builds
        // elsewhere (WSL): its own system's temp, this Windows path means nothing there.
        None => (
            "cargo",
            forge_decide::with_owned_env(cargo_args, &tmp).unwrap_or_else(|| {
                say(&format!("temp {tmp} cannot be handed to cargo's command line (quote in the path): a cargo config [env] may override it"));
                cargo_args.to_vec()
            }),
        ),
    };
    // A WSL runner's build lives in a scope the door reads (forge_decide::wsl_scope): counted once, never twice.
    let wsl = if cfg!(windows) { s.runner.as_deref().and_then(|r| forge_decide::wsl_scope(r, std::process::id())) } else { None };
    let wsl_unit = wsl.as_ref().map(|(d, u)| format!("{d}/{u}.scope"));
    let budget = Duration::from_secs(s.budget_s);
    let first = Instant::now();
    // Time spent waiting at the memory door: never the build's, taken off its budget (forge_decide::over_budget).
    let mut waited = Duration::ZERO;
    // One TURN per admission: a build that gives way under memory pressure starts again once admitted
    // (cargo keeps what it compiled: nothing is lost but the crates in flight).
    // Asked the arbiter again once make-room freed memory (see the door's refusal below): once per build.
    let mut readmitted = false;
    // The ceiling this run last failed AT: never asked again at or under it (forge_decide::above_hit).
    let mut last_hit: Option<u64> = None;
    let code = loop {
        let mut env: Vec<(&str, String)> = forge_decide::OWNED_ENV.iter().map(|v| (*v, tmp.clone())).collect();
        env.push(("CARGO_TARGET_DIR", target.to_string_lossy().into_owned()));
        // ⚠️ The jobs the ARBITER gave, handed down (WSLENV under Windows): never cargo's default of every core.
        // ⚠️ The place is HANDED DOWN: a child that would take a place (WSL's cargo wrapper runs forge
        // --hold-lock) MUST see that its parent holds one, or it waits for itself forever. The claim is true
        // exactly as long as this child lives (forge releases the place after it ends).
        // Both in ONE hand_down: WSLENV must name both (see hand_down).
        // The runner's report (forge_decide::Report) starts absent each turn: a stale one never measures.
        let _ = std::fs::remove_file(&report);
        let mut down = vec![
            ("CARGO_BUILD_JOBS", adm.jobs.to_string()),
            (LOCK_HELD, adm.place.name.clone()),
            (forge_os::REPORT_VAR, report.to_string_lossy().into_owned()),
        ];
        if let Some((_, unit)) = &wsl {
            down.push((forge_os::WSL_SCOPE_VAR, unit.clone()));
        }
        env.extend(forge_os::hand_down(&down));
        if !adm.alone || adm.jobs < u32::try_from(forge_os::places()).unwrap_or(u32::MAX) {
            say(&format!("{} job(s), beside {} build(s)", adm.jobs, forge_os::running(&s.lock, Some(adm.place.index)).len()));
        }
        // ⚠️ The build's tree dies with forge, however forge dies (forge_os::TreeGuard): `guard` is released on
        // every path where forge itself ends the build, NEVER dropped silently.
        // What the build will write to a RAM-disk target is memory too (the disk driver's): held beside.
        // A runner that reported its own RAM disk builds THERE: no phantom floor beside it (forge_decide::beside_mb).
        let in_ceiling_disk = forge_os::read_need(&s.name).is_some_and(|n| n.inside_mb > 0) || forge_os::read_disk_free(&s.name).is_some();
        // What the target already holds is already taken from the machine: reserved once, never twice.
        // 🛑 ONE reading of what this target holds, read again after the build: its growth is THIS build's (see below).
        let own_before_mb = if s.ram_target { forge_os::tree_mb(&target) } else { 0 };
        let already_mb = if in_ceiling_disk { 0 } else { own_before_mb };
        let beside = forge_decide::beside_mb(s.ram_target, forge_os::read_disk_need(&s.name), in_ceiling_disk, already_mb);
        let job = format!("{}{}", forge_os::BUILD_JOB, s.name);
        // The door jobs this build needs (forge.conf `needs`): never asked to stop for it, even while it waits.
        let needs: Vec<&str> = s.needs.iter().map(String::as_str).collect();
        // ⚠️ The door is asked WITHOUT waiting first: forge's arithmetic and the door's may disagree (the door
        // also counts a WSL VM inside vmmemWSL), and a silent wait there held the place for 18 min behind an
        // idle bench VM (2026-12-07). Refused ⇒ SAID, make-room run while the door still refuses, then wait.
        adm.ceiling = forge_decide::above_hit(adm.ceiling, last_hit);
        let asked = forge_os::start(&job, adm.ceiling, beside, s.priority, false, adm.jobs, &needs, program, &args, &work, &env, wsl_unit.as_deref());
        let started = match asked {
            // ⚠️ Cores held by builds or work at least as important: WAIT for them (the kernel wakes the door at their
            // end), never a failure and never make-room (cores are not memory: nothing to free).
            Err(e) if e.starts_with(forge_os::DOOR_CORES_BUSY) => {
                let l = format!("waiting for cores ({e})");
                say(&l);
                journal(s, &l);
                door_wait(s, &mut adm, &job, beside, &needs, program, &args, &work, &env, wsl_unit.as_deref(), &mut waited)
            }
            Err(e) if e.starts_with(forge_os::DOOR_REFUSED) => {
                let l = forge_decide::door_refused(&e, !s.make_room.is_empty());
                say(&l);
                journal(s, &l);
                // The door grants anything between min and max: MIN is what must fit.
                let fits = |a: &Admitted| forge_os::door_fits(a.ceiling.0.saturating_add(beside));
                make_room_while(s, &work, &|| !fits(&adm));
                // ⚠️ make-room may have freed far more than the refused part (a stopped VM gives its whole memory):
                // the jobs were counted BEFORE it, so the arbiter is asked again, ONCE (never a loop with the halving
                // below). 08/12/2026: 4 jobs counted beside a running VM, VM stopped, 4 kept: 55.0 s.
                if forge_decide::readmit_after_room(readmitted, !s.make_room.is_empty()) {
                    readmitted = true;
                    drop(adm);
                    adm = match admission(&s.lock, Some(&s.name), s.floor_ram_mb, &target, u32::MAX) {
                        Ok(a) => a,
                        Err(e) => {
                            say(&e);
                            return forge_decide::door_exit(&e, forge_os::GAVE_UP);
                        }
                    };
                    continue;
                }
                // ⚠️ Still refused with nothing to wait for: fewer jobs, a smaller reservation, NEVER an endless wait
                // (07/12/2026: 12 jobs, 6956 MB, the door could grant 6906; the test run waited until the bench cut it).
                if !fits(&adm) {
                    // The door is asked for each smaller count, its least ceiling as `admission` would compute it.
                    // Unmeasured: the ceiling does not shrink with the jobs, so it halves as before.
                    let (need, half) = (forge_os::need_now(&s.name), adm.jobs / 2);
                    let door = |j: u32| match need {
                        Some(n) => forge_os::door_fits(forge_decide::ceiling(Some(n), n.reserve(j), 0).0.saturating_add(beside)),
                        None => j <= half,
                    };
                    if let Some(fewer) = forge_decide::fewer_jobs(adm.jobs, door) {
                        let l = format!("still refused by the door: {fewer} job(s) instead of {}", adm.jobs);
                        say(&l);
                        journal(s, &l);
                        drop(adm);
                        adm = match admission(&s.lock, Some(&s.name), s.floor_ram_mb, &target, fewer) {
                            Ok(a) => a,
                            Err(e) => {
                                say(&e);
                                return forge_decide::door_exit(&e, forge_os::GAVE_UP);
                            }
                        };
                        continue;
                    }
                }
                door_wait(s, &mut adm, &job, beside, &needs, program, &args, &work, &env, wsl_unit.as_deref(), &mut waited)
            }
            r => r,
        };
        let (mut child, mut guard) = match started {
            Ok(c) => {
                BUILDING.store(true, std::sync::atomic::Ordering::SeqCst);
                c
            }
            Err(e) => {
                say(&e);
                return forge_decide::door_exit(&e, forge_os::GAVE_UP);
            }
        };
        // The KERNEL says when cargo ends (a waiting thread), never a polling loop: the main thread only wakes
        // once a second to judge the floors, the pressure and the budget (the only legitimate timer: running
        // vs stuck cannot be decided).
        let (tx, rx) = std::sync::mpsc::channel();
        // 🛑 An ask to give way is a ledger write: the kernel wakes this loop at once (`None`), never the
        // once-a-second turn (2026-12-20: a bench copy of rank 2 waited 568 ms behind such a look).
        let wake = tx.clone();
        std::thread::spawn(move || loop {
            forge_os::TreeGuard::wait_ledger_change(WATCH_EVERY);
            if wake.send(None).is_err() {
                break;
            }
        });
        std::thread::spawn(move || {
            let _ = tx.send(Some(child.wait().map(|st| st.code().unwrap_or(1)).unwrap_or(1)));
        });
        let mut last_turn = Instant::now();
        let mut grace_used = false;
        let mut lowest = adm.start_ram;
        let mut crowded = !adm.alone;
        let mut high_since: Option<Instant> = None;
        let mut kernel_told = false;
        let mut hit = false;
        let end = |guard: &mut forge_os::TreeGuard, m: &str| {
            guard.stop();
            let until = Instant::now() + Duration::from_secs(5);
            while let Ok(None) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {}
            guard.release();
            say(m);
            journal(s, m);
        };
        let turn = loop {
            let left = budget.saturating_sub(first.elapsed().saturating_sub(waited));
            match rx.recv_timeout(left.min(WATCH_EVERY)) {
                Ok(Some(c)) => break Ok(c),
                // Woken by the ledger: only an ask to give way is judged before the turn is due (the floors stay
                // judged once a second, whatever the ledger does).
                Ok(None) if last_turn.elapsed() < WATCH_EVERY && guard.asked_to_yield().is_none() => continue,
                Ok(None) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break Ok(1),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            last_turn = Instant::now();
            // Linux reads the hit only while the scope lives: asked every watch turn (Windows keeps it).
            hit |= guard.hit_ceiling();
            if forge_decide::over_budget(first.elapsed(), waited, budget) {
                end(&mut guard, &format!("OVER BUDGET: cargo {} ran past {} s; its own process tree was stopped", cargo_args.join(" "), s.budget_s));
                return OVER_BUDGET;
            }
            let r = forge_os::reading(&target);
            lowest = match (lowest, forge_os::memory_left(r)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let others = forge_os::running(&s.lock, Some(adm.place.index));
            crowded |= !others.is_empty();
            let youngest = others.iter().all(|o| o.started <= adm.place.started);
            let give_way = forge_decide::on_pressure(youngest, others.is_empty(), adm.jobs);
            let yield_now = |why: String| match give_way {
                forge_decide::Yield::Retry { jobs } => Some((why, jobs)),
                forge_decide::Yield::Keep => None,
            };
            let psi = forge_os::memory_pressure();
            // Since when the kernel's stall has stayed at the OS killer's level (forge_decide::CUT_FULL_PCT).
            high_since = if psi.is_some_and(|p| p >= forge_decide::CUT_FULL_PCT) { high_since.or(Some(Instant::now())) } else { None };
            let mut gave_way = None;
            if forge_decide::crossed(r, f).is_some() {
                // Give back first: a turn that evicted something NEVER cuts; cut only when nothing is left to give.
                let given = evict_until_clear(s, &target);
                for l in &given {
                    say(l);
                    journal(s, l);
                }
                if given.is_empty() && let Some(c) = forge_decide::crossed(forge_os::reading(&target), f) {
                    let now = forge_os::reading(&target);
                    let ram_low = forge_decide::pressure(forge_os::memory_left(now), s.floor_ram_mb, None);
                    // Only the RAM reserve crossed, alone, where the kernel reports stalls (Linux): the kernel
                    // decides, never this floor alone (forge_decide::cut_alone; measured on the 2 GB VM).
                    let kernel_decides = ram_low && others.is_empty() && psi.is_some() && forge_decide::crossed(now, forge_decide::Floors { ram_mb: 0, ..f }).is_none();
                    let held_s = high_since.map(|t| t.elapsed().as_secs());
                    if ram_low && !others.is_empty() {
                        // Several builds: the youngest gives way, the older ones keep their work (no cut).
                        gave_way = yield_now(c);
                    } else if kernel_decides && grace_used {
                        // make-room already ran once in this run: never again each second while the kernel decides.
                        gave_way = yield_now(c.clone());
                        if gave_way.is_none() && forge_decide::cut_alone(true, true, held_s) {
                            end(&mut guard, &format!("CUT: {c}, and the kernel stalled every task {} % of the time for {} s: this machine cannot hold this build", forge_decide::CUT_FULL_PCT, forge_decide::CUT_FULL_FOR_S));
                            return CUT;
                        }
                        if gave_way.is_none() && !kernel_told {
                            say(&format!("{c} with a single job: the kernel decides (cut at a stall of {} % held {} s; on true exhaustion it kills this build first)", forge_decide::CUT_FULL_PCT, forge_decide::CUT_FULL_FOR_S));
                            kernel_told = true;
                        }
                    } else {
                        let (ran, cleared) = make_room(s, &work, &target);
                        let (cut, g) = forge_decide::cut_after_room(ran, cleared, grace_used);
                        grace_used = g;
                        if cut {
                            let c = forge_decide::crossed(forge_os::reading(&target), f).unwrap_or_else(|| "a floor".into());
                            gave_way = if ram_low { yield_now(c.clone()) } else { None };
                            if gave_way.is_none() && !(kernel_decides && !forge_decide::cut_alone(true, true, held_s)) {
                                end(&mut guard, &format!("CUT: {c}; cargo's own process tree was stopped"));
                                return CUT;
                            }
                        }
                    }
                }
            } else if forge_decide::pressure(forge_os::memory_left(r), s.floor_ram_mb, psi) {
                let left = forge_os::memory_left(r).map_or("unknown".into(), |m| format!("{m} MB"));
                let why = format!("memory pressure (memory left {left}, reserve {} MB{})", s.floor_ram_mb, psi.map_or(String::new(), |p| format!(", PSI full avg10 {p:.1} %")));
                gave_way = yield_now(why.clone());
                // ⚠️ Alone with ONE job and the machine really failing (its reserve eaten, or the OS killer's own
                // stall held, forge_decide::cut_alone): this machine cannot hold this build. Cut it rather than
                // let the whole machine thrash. A milder stall keeps going: a cut throws the build away.
                let reserve_eaten = forge_decide::pressure(forge_os::memory_left(r), s.floor_ram_mb, None);
                if gave_way.is_none() && others.is_empty() && forge_decide::cut_alone(reserve_eaten, psi.is_some(), high_since.map(|t| t.elapsed().as_secs())) {
                    end(&mut guard, &format!("CUT: {why} with a single job and nothing else building: this machine cannot hold this build"));
                    return CUT;
                }
            }
            // A more important job waits at the memory door for the room this build holds: it gives way
            // with the same jobs, and the door lets it back once that job is done (admit's claim).
            if gave_way.is_none() && let Some(who) = guard.asked_to_yield() {
                gave_way = Some((format!("{who} matters more and waits for the memory this build holds"), adm.jobs));
            }
            if let Some((why, jobs)) = gave_way {
                end(&mut guard, &format!("GAVE WAY: {why}; its tree was stopped, it starts again with {jobs} job(s) once there is room"));
                break Err(jobs);
            }
        };
        // A build that failed AT its memory ceiling failed for want of memory, not for its code: its need grows
        // and it starts again (the door decides whether the machine holds the bigger ceiling, else REFUSED).
        hit |= guard.hit_ceiling();
        let turn = match turn {
            // The runner's own word counts too (`ceiling-exit`): a WSL build is killed in its scope, out of sight.
            Ok(code) if code != 0 && (hit || s.ceiling_exit == Some(code)) => {
                let at = guard.ceiling_mb().unwrap_or(adm.ceiling.1);
                last_hit = Some(at);
                // What its RAM disk took when it was stopped (the runner reports it on its ceiling-exit too): that
                // part grows the disk, never the jobs (forge_decide::grown_need).
                let disk_at_hit = std::fs::read_to_string(&report).ok().and_then(|t| forge_decide::parse_report(&t).ok()).and_then(|r| r.ram_disk_mb);
                let grown = forge_decide::grown_need(forge_os::read_need(&s.name), at, adm.jobs, disk_at_hit);
                forge_os::write_need(&s.name, grown);
                let m = format!("OVER ITS MEMORY CEILING: cargo failed at the {at} MB the door gave it; its need is now {} MB, it starts again", grown.whole_mb);
                say(&m);
                journal(s, &m);
                Err(adm.jobs)
            }
            t => t,
        };
        match turn {
            Ok(code) => {
                // The need on THIS machine: what the runner reported (its biggest process, its in-ceiling RAM
                // disk), else the biggest single process (native builds) or the RAM it took over its jobs.
                let took = match (adm.start_ram, lowest) {
                    (Some(a), Some(l)) => a.saturating_sub(l),
                    _ => 0,
                };
                let whole = took.max(forge_os::peak_build_mb().unwrap_or(0));
                let reported = match std::fs::read_to_string(&report) {
                    Ok(t) => forge_decide::parse_report(&t).unwrap_or_else(|e| {
                        say(&format!("runner report refused, measured without it: {e}"));
                        forge_decide::Report::default()
                    }),
                    Err(_) => forge_decide::Report::default(),
                };
                let measured = forge_decide::measured_from(took, adm.jobs, forge_os::peak_process_mb(), whole, reported);
                let known = forge_os::read_need(&s.name);
                // A crowded build counts the others' memory as its own: kept only when nothing is known, PROVISIONAL (next_need).
                // ⚠️ Only a build that SUCCEEDED measures: a refused or failed one ran a fraction of the work
                // (measured 06/12/2026: a runner refused at once wrote "4 MB", every core would then be given).
                // The RAM-disk growth = what THIS target grew by (never lowered: forge_os::record_own_growth, its only door).
                // ⚠️ NEVER the drive's free space again: it counted every other build writing to the same RAM disk
                // at the same time, kept as a maximum forever. Paid on 2026-12-20: forge's need read 2 332 MB for a
                // 283 MB target, `forge test` of binaries already built asked 5 125 MB and waited 600 s, given up.
                if code == 0 && s.ram_target {
                    forge_os::record_own_growth(&s.name, &target, own_before_mb);
                }
                // The room its RAM disk has left: the bound of the next build's disk (always the latest, never a maximum).
                if code == 0
                    && let Some(free) = reported.ram_disk_free_mb
                {
                    forge_os::write_disk_free(&s.name, free);
                }
                if code == 0
                    && let Some(m) = measured
                    && let Some((need, provisional)) = forge_decide::next_need(known, forge_os::need_is_provisional(&s.name), m, crowded)
                {
                    if Some(need) != known {
                        forge_os::write_need(&s.name, need);
                    }
                    forge_os::set_need_provisional(&s.name, provisional);
                }
                let units = forge_os::rebuilt_units(&target, build_began);
                say(&forge_decide::rebuilt_line(&units));
                if code == 0
                    && let Some((newest, _)) = &newest_at_start
                {
                    let last = forge_os::read_last_build(&s.name);
                    let rebuilt = units.iter().map(|u| u.1).sum();
                    if let Some(l) = forge_decide::rebuild_without_change(last.as_ref().map(|(k, t)| (k.as_str(), *t)), &key, *newest, rebuilt) {
                        say(&l);
                        journal(s, &l);
                    }
                    forge_os::write_last_build(&s.name, &key, *newest);
                }
                break code;
            }
            Err(jobs) => {
                let lock = s.lock.clone();
                drop(adm);
                // It gave way and waits again: a caller already gone ends it now (never a wait for nobody).
                BUILDING.store(false, std::sync::atomic::Ordering::SeqCst);
                if CALLER_GONE.load(std::sync::atomic::Ordering::SeqCst) {
                    caller_ended();
                }
                adm = match admission(&lock, Some(&s.name), s.floor_ram_mb, &target, jobs) {
                    Ok(a) => a,
                    Err(e) => {
                        say(&e);
                        return forge_decide::door_exit(&e, forge_os::GAVE_UP);
                    }
                };
            }
        }
    };
    drop(adm);
    let _ = std::fs::write(target.join(STAMP), forge_os::now().to_string());
    let secs = first.elapsed().as_secs_f32();
    if code == 0 {
        if let Some(ceiling) = s.ceiling_mb {
            let mb = forge_os::tree_bytes(&target, &|r| r.split(['/', '\\']).any(|c| c == "incremental")) / (1024 * 1024);
            if mb > ceiling {
                let m = format!("OVER CEILING: {} is {mb} MB without incremental (ceiling {ceiling}): split the crate or drop a library, never raise the ceiling", target.display());
                say(&m);
                journal(s, &m);
                return OVER_CEILING;
            }
        }
        // Library cache rewritten ONLY when its fingerprint changed: the SSD sees a write only then.
        if let (Some(cache), Some(fp)) = (s.cache.as_deref(), fp.as_deref()) {
            let cache = Path::new(cache);
            if std::fs::read_to_string(cache.join(CACHE_MARK)).unwrap_or_default().trim() != fp {
                let fresh = cache.with_extension("forge-new");
                let _ = std::fs::remove_dir_all(&fresh);
                match forge_os::copy_tree(&target, &fresh, &|r| forge_decide::cache_leaves_out(r)).and_then(|b| {
                    std::fs::write(fresh.join(CACHE_MARK), fp).map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_dir_all(cache);
                    std::fs::rename(&fresh, cache).map_err(|e| e.to_string())?;
                    Ok(b)
                }) {
                    Ok(b) => say(&format!("library cache rewritten ({} MB): dependencies changed", b / (1024 * 1024))),
                    Err(e) => say(&format!("library cache not rewritten: {e}")),
                }
            }
        }
    }
    journal(s, &format!("cargo {} => {code} in {secs:.1} s", cargo_args.join(" ")));
    code
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "--hold-lock" {
        std::process::exit(hold_lock());
    }
    // Started by forge itself next to each build on Unix (forge_os::start), never by hand.
    if args.len() == 1 && args[0] == "--guard" {
        std::process::exit(forge_os::guard_main());
    }
    // Machine-wide, outside any project: never reads a forge.conf.
    if args.len() == 1 && args[0] == "--evict-idle" {
        std::process::exit(evict_idle(false));
    }
    if args.len() == 2 && args[0] == "--evict-idle" && args[1] == "all" {
        std::process::exit(evict_idle(true));
    }
    // Before any settings are read: the file it completes may lack a key this forge requires.
    if args.len() == 2 && args[0] == "--fill-machine" {
        std::process::exit(fill_machine_file(Path::new(&args[1])));
    }
    let code = match load(&mut args) {
        Err(e) => {
            say(&e);
            REFUSED
        }
        Ok((conf, s)) => match args.first().map(String::as_str) {
            Some("--status") => status(&conf, &s),
            // For scripts that run what was built (`$(forge --print-target)/debug/x`): nothing else printed.
            Some("--print-target") => {
                println!("{}", s.target);
                0
            }
            Some("--install") if args.len() == 3 => install(&s, &args[1], &forge_os::native_folder(&args[2])),
            Some("--check") => {
                println!("forge.conf read whole: OK ({})", conf.display());
                0
            }
            None => {
                say("usage: forge [--conf <file>] <cargo arguments> | --status | --check");
                REFUSED
            }
            Some(_) => build(&conf, &s, &args),
        },
    };
    std::process::exit(code);
}

#[cfg(test)]
mod caller_guard {
    /// The caller watch is armed BEFORE the first wait (place or door): a caller killed while forge waits ends
    /// forge (07/12/2026: two orphans held the machine's builds). Red on a sabotage: the watch removed.
    #[test]
    fn the_caller_watch_is_armed_before_the_first_wait() {
        assert_eq!(armed_first(include_str!("main.rs")), Ok(()));
        let sab = include_str!("main.rs").replace("\r\n", "\n").replacen("    forge_os::on_caller_end(caller_ended);\n", "", 1);
        assert!(armed_first(&sab).is_err(), "guard blind to the watch removed");
    }

    fn armed_first(src: &str) -> Result<(), String> {
        let src = src.replace("\r\n", "\n");
        let w = src.find("    forge_os::on_caller_end(caller_ended);\n").ok_or("caller watch never armed")?;
        let a = src.find("let mut adm = match admission(").ok_or("no first admission")?;
        if w < a { Ok(()) } else { Err("caller watch armed after the first wait".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::BUILDING;

    /// A caller that ends while forge waits for its place ends forge (`caller_ended`): that holds only if
    /// nothing counts as building before `forge_os::start`. Sabotage (seen blind by assay, 2026-12-11): `true`.
    #[test]
    fn nothing_builds_before_the_build_starts() {
        assert!(!BUILDING.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// The `forge_os::start` calls that WAIT (`s.priority, true,`) outside `door_wait`: each one would hold its
    /// place's whole reservation while it waits (the Trinity's rule 3).
    fn waits_outside_door_wait(src: &str) -> Vec<String> {
        let body = src.split("\nmod tests {").next().unwrap_or(src);
        let mut out = Vec::new();
        let mut inside = false;
        for l in body.lines() {
            if l.starts_with("fn door_wait(") {
                inside = true;
            } else if inside && l.starts_with('}') {
                inside = false;
            } else if !inside && l.contains("forge_os::start(") && l.contains("s.priority, true,") {
                out.push(l.trim().to_string());
            }
        }
        out
    }

    /// THE TRINITY, rule 3: a build waits at the memory door ONLY through `door_wait`, which reserves nothing while
    /// it waits. Sabotage seen red: a waiting `forge_os::start` written back in `run` (as it was until 2026-12-20).
    #[test]
    fn a_build_waits_at_the_door_only_through_door_wait() {
        let src = include_str!("main.rs");
        assert_eq!(waits_outside_door_wait(src), Vec::<String>::new());
        let body = src.split("\nmod tests {").next().unwrap_or(src);
        assert_eq!(body.matches("door_wait(s, &mut adm,").count(), 2, "both door waits (cores, memory) go through door_wait");
        let sabotaged = "fn run() {\n    let r = forge_os::start(&job, adm.ceiling, beside, s.priority, true, adm.jobs);\n}\n";
        assert_eq!(waits_outside_door_wait(sabotaged).len(), 1, "a waiting start outside door_wait is seen");
    }

    /// Body of `fn <name>(` up to its closing brace at the start of a line.
    fn body_of<'a>(src: &'a str, name: &str) -> &'a str {
        let from = src.find(&format!("\nfn {name}(")).map_or("", |i| &src[i..]);
        from.find("\n}\n").map_or(from, |e| &from[..e])
    }

    /// Every wait for room forge does ON ITS OWN is declared in the caller's wait report (`admit::waiting`), so a bench
    /// takes it off its limit (2026-12-20: a bench step cut at 60 s while its build was green). Sabotage: the
    /// declaration removed from one of them is seen.
    #[test]
    fn every_wait_of_forges_own_is_declared_in_the_wait_report() {
        let src = include_str!("main.rs");
        for f in ["admission", "make_room_while"] {
            assert!(body_of(src, f).contains("admit::waiting("), "{f} waits for room without declaring it");
        }
        let sabotaged = src.replacen("admit::waiting(\"arbiter\")", "None.unwrap()", 1);
        assert!(!body_of(&sabotaged, "admission").contains("admit::waiting("), "the guard sees a wait left undeclared");
    }
}
