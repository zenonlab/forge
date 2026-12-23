//! Memory given back: idle build directories (parked, evicted, leased at the door) and the project's make-room.
use super::*;

pub(crate) fn floors(s: &Settings) -> Floors {
    Floors { disk_mb: s.floor_disk_mb, ram_mb: forge_os::ram_floor_mb(), commit_mb: s.floor_commit_mb }
}

/// Idle build directories of the other projects under the eviction root.
pub(crate) fn idle(root: &Path) -> Vec<Idle> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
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
pub(crate) fn evict_one(s: &Settings, root: &Path, name: &str) -> (Result<Option<u64>, String>, Option<String>) {
    let mut said = None;
    let r = forge_os::remove_tree_with(&root.join(name), &mut |dir| {
        said = s.park.as_deref().map(|park| park_one(Path::new(park), dir, name, s.park_max_mb));
    });
    (r, said)
}

/// Parks `dir` as `<park>/<name>` (only what changed written), marks when and how big, then keeps the whole
/// park under `park-max-mb` (oldest parked leave first, never this one).
pub(crate) fn park_one(park: &Path, dir: &Path, name: &str, max_mb: u64) -> String {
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
pub(crate) fn evict_until_clear(s: &Settings, target: &Path) -> Vec<String> {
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
pub(crate) fn evict_idle(all: bool) -> i32 {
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
pub(crate) fn lease_build_dirs(root: &Path) -> i32 {
    let names = forge_decide::eviction_order(idle(root), "", NEVER_EVICTED);
    let idle_mb: u64 = names.iter().map(|n| forge_os::tree_bytes(&root.join(n), &|_| false)).sum::<u64>() / (1024 * 1024);
    let live = forge_os::door_pids(forge_decide::BUILD_DIRS_LEASE);
    let state = root.join(LEASE_FILE);
    let held = forge_decide::held_lease(&live, std::fs::read_to_string(&state).ok().and_then(|t| forge_decide::first_number(&t)));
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
    let Ok(me) = forge_os::own_exe() else {
        say("REFUSED: cannot find forge itself for the lease's release");
        return REFUSED;
    };
    match lease(forge_decide::BUILD_DIRS_LEASE, mb, &[me.to_string_lossy().into_owned(), "--evict-idle".into(), "all".into()], "forge-build-dirs-lease") {
        Ok(()) => {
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

/// Declares `mb` held under `name` to the memory door until a waiting request makes it run `release`.
fn lease(name: &str, mb: u64, release: &[String], unit: &str) -> Result<(), String> {
    let admit = forge_os::admit_program().ok_or("admit is neither next to forge nor on the PATH")?;
    let mut words: Vec<String> = [admit.to_string_lossy().as_ref(), "hold", "--name", name, "--mb", &mb.to_string(), "--stops-when-idle", "--"].map(String::from).to_vec();
    words.extend_from_slice(release);
    forge_os::start_outliving(&words, unit).map(|_| ())
}

/// After each `forge --linux` build, green or not: what its directory holds is memory of the other system, invisible to
/// `lease_build_dirs` (2026-12-23: 1,063 MB of three projects, under no lease). Never the build's verdict: said only.
pub(crate) fn lease_linux_dir(s: &Settings) {
    let Some((size, release)) = forge_config::linux_dir(s.runner.as_deref().unwrap_or_default(), &s.name) else { return };
    let mb = forge_os::said(&size).and_then(|t| forge_decide::first_number(&t)).unwrap_or(0);
    let name = forge_config::linux_lease(&s.name);
    let live = forge_os::door_pids(&name);
    let declare = match forge_decide::lease_step(forge_decide::held_lease(&live, forge_os::read_leased(&s.name)), mb) {
        forge_decide::LeaseStep::Keep => return,
        forge_decide::LeaseStep::End => None,
        forge_decide::LeaseStep::Declare(mb) => Some(mb),
    };
    for pid in live {
        forge_os::end_process(pid);
    }
    if let Some(mb) = declare {
        match lease(&name, mb, &release, &format!("{}-lease", s.name)) {
            Ok(()) => forge_os::write_leased(&s.name, mb),
            Err(e) => say(&format!("the {mb} MB of its directory are under no lease of the memory door: {e}")),
        }
    }
}

/// `make-room` commands in order, measuring after each: (any ran, floors clear at the end).
pub(crate) fn make_room(s: &Settings, work: &Path, target: &Path) -> (bool, bool) {
    let f = floors(s);
    let ran = make_room_while(s, work, &|| forge_decide::crossed(forge_os::reading(target), f).is_some());
    (ran, forge_decide::crossed(forge_os::reading(target), f).is_none())
}

/// `make-room` commands in order while `short()` still holds, measured before each: any ran.
pub(crate) fn make_room_while(s: &Settings, work: &Path, short: &dyn Fn() -> bool) -> bool {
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
