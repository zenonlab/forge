//! `forge [--conf <file>] <cargo arguments...>`: runs ONE cargo command for the project whose `forge.conf`
//! is found from the current folder upwards, under the machine-wide lock, with its build directory and
//! scratch files where the project declared them, watched against its floors and its budget.
//!   forge build --release -q -p x      any cargo command, arguments passed as they are
//!   forge --status                     the project's settings, what the machine has left, idle projects
//!   forge --print-target               the build directory alone (scripts run what they built from it)
//!   forge --hold-lock                  holds the machine lock until stdin closes (a build forge does not start)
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
/// The machine file's name beside the forge executable.
const MACHINE_FILE: &str = "forge-machine.conf";
/// Variable naming the lock forge holds for its child (`hand_down`): its value is the lock's name.
const LOCK_HELD: &str = "FORGE_LOCK_HELD";
/// Journal size cap: past it, the older half is dropped.
const JOURNAL_MAX: u64 = 256 * 1024;

fn say(s: &str) {
    eprintln!("forge: {s}");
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

/// `forge --hold-lock`: takes the machine lock (waiting for it), prints `HELD`, keeps it until its standard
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
    let claimed = std::env::var(LOCK_HELD).is_ok_and(|v| v == name);
    let guard = match if claimed { forge_os::try_lock(&name) } else { forge_os::lock(&name).map(Some) } {
        Ok(g) => g,
        Err(e) => {
            say(&e);
            return REFUSED;
        }
    };
    println!("{}", if guard.is_some() { "HELD" } else { "HELD (by forge)" });
    use std::io::{Read, Write};
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    drop(guard);
    0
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
    let s = forge_config::parse(&text, &machine, &|k| std::env::var(k).ok()).map_err(|e| match &absent {
        Some(p) => format!("{e} [no machine file: write {p} (keys: README, Settings) or set FORGE_MACHINE_CONF]"),
        None => e,
    })?;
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
        .map(|e| {
            let p = e.path();
            let last = forge_os::mtime(&p.join(STAMP)).or_else(|| forge_os::mtime(&p)).unwrap_or(0);
            Idle { name: e.file_name().to_string_lossy().into_owned(), last_built: last }
        })
        .collect()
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
        match forge_os::remove_tree(&root.join(&name)) {
            Ok(b) => done.push(format!("evicted idle {name} ({} MB)", b / (1024 * 1024))),
            Err(e) => done.push(format!("could not evict {name}: {e}")),
        }
    }
    done
}

/// `make-room` commands in order, measuring after each: (any ran, floors clear at the end).
fn make_room(s: &Settings, work: &Path, target: &Path) -> (bool, bool) {
    let f = floors(s);
    let mut ran = false;
    for cmd in &s.make_room {
        if forge_decide::crossed(forge_os::reading(target), f).is_none() {
            break;
        }
        ran = true;
        let m = match forge_os::run(cmd, work) {
            Ok(c) => format!("make-room: {} => {c}", cmd.join(" ")),
            Err(e) => format!("make-room: {} => {e}", cmd.join(" ")),
        };
        say(&m);
        journal(s, &m);
    }
    (ran, forge_decide::crossed(forge_os::reading(target), f).is_none())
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
    match forge_os::try_lock(&s.lock) {
        Ok(Some(_)) => println!("lock free"),
        Ok(None) => println!("lock HELD by a running build"),
        Err(e) => println!("{e}"),
    }
    0
}

fn build(conf: &Path, s: &Settings, cargo_args: &[String]) -> i32 {
    let base = conf.parent().unwrap_or(Path::new("."));
    let work = base.join(&s.workdir);
    let target = PathBuf::from(&s.target);
    let temp = PathBuf::from(&s.temp);
    // A RAM disk not mounted (machine just started, RamDyn down) is refused by name: never a build that
    // would create the folders elsewhere.
    if let Some(drive) = target.ancestors().last().filter(|d| !d.as_os_str().is_empty() && !d.exists()) {
        say(&format!("REFUSED: drive {} of {} does not exist", drive.display(), target.display()));
        return REFUSED;
    }
    if let Err(e) = std::fs::create_dir_all(&target).and_then(|_| std::fs::create_dir_all(&temp)) {
        say(&format!("REFUSED: cannot create {} or {} ({e})", target.display(), temp.display()));
        return REFUSED;
    }
    let _lock = match forge_os::try_lock(&s.lock) {
        Ok(Some(l)) => l,
        Ok(None) => {
            say(&format!("REFUSED: another RAM-disk build holds {}", s.lock));
            return REFUSED;
        }
        Err(e) => {
            say(&e);
            return REFUSED;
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
    // Library cache: restored ONLY into an empty build directory.
    let fp = s.cache.as_ref().map(|_| cache_fingerprint(&work));
    if let (Some(cache), Some(fp)) = (s.cache.as_deref(), fp.as_deref()) {
        let cache = Path::new(cache);
        let empty = std::fs::read_dir(&target).map(|mut d| d.next().is_none()).unwrap_or(true);
        if empty && cache.join(CACHE_MARK).is_file() {
            let t0 = Instant::now();
            match forge_os::copy_tree(cache, &target, &|r| forge_decide::cache_leaves_out(r)) {
                Ok(b) => say(&format!("library cache restored ({} MB, {} ms){}", b / (1024 * 1024), t0.elapsed().as_millis(), if std::fs::read_to_string(cache.join(CACHE_MARK)).unwrap_or_default().trim() == fp { "" } else { ", made under other dependencies: cargo rebuilds what changed" })),
                Err(e) => say(&format!("library cache not restored: {e}")),
            }
        }
    }
    let tmp = temp.to_string_lossy().into_owned();
    let mut env = vec![("TEMP", tmp.clone()), ("TMP", tmp.clone()), ("TMPDIR", tmp), ("CARGO_TARGET_DIR", target.to_string_lossy().into_owned())];
    // ⚠️ The lock is HANDED DOWN: a child that would take the same lock (WSL's cargo wrapper takes this very
    // kernel mutex) MUST see that its parent holds it, or it waits for itself forever. The claim is true
    // exactly as long as this child lives (forge releases the lock after it ends).
    env.extend(forge_os::hand_down(LOCK_HELD, &s.lock));
    let (program, args): (&str, Vec<String>) = match &s.runner {
        Some(r) => (r[0].as_str(), r[1..].iter().chain(cargo_args).cloned().collect()),
        None => ("cargo", cargo_args.to_vec()),
    };
    let started = Instant::now();
    // ⚠️ The build's tree dies with forge, however forge dies (forge_os::TreeGuard): `guard` is released on
    // every path where forge itself ends the build, NEVER dropped silently.
    let (mut child, mut guard) = match forge_os::start(program, &args, &work, &env) {
        Ok(c) => c,
        Err(e) => {
            say(&e);
            return REFUSED;
        }
    };
    // The KERNEL says when cargo ends (a waiting thread), never a polling loop: the main thread only wakes
    // once a second to judge the floors and the budget (the only legitimate timer: running vs stuck cannot be decided).
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait().map(|st| st.code().unwrap_or(1)).unwrap_or(1));
    });
    let budget = Duration::from_secs(s.budget_s);
    let mut grace_used = false;
    let mut stop = |m: String, code: i32| {
        guard.stop();
        let _ = rx.recv_timeout(Duration::from_secs(5));
        guard.release();
        say(&m);
        journal(s, &m);
        code
    };
    let code = loop {
        let left = budget.saturating_sub(started.elapsed());
        match rx.recv_timeout(left.min(WATCH_EVERY)) {
            Ok(c) => break c,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break 1,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if started.elapsed() >= budget {
            return stop(format!("OVER BUDGET: cargo {} ran past {} s; its own process tree was stopped", cargo_args.join(" "), s.budget_s), OVER_BUDGET);
        }
        if forge_decide::crossed(forge_os::reading(&target), f).is_some() {
            // Give back first: a turn that evicted something NEVER cuts; cut only when nothing is left to give.
            let given = evict_until_clear(s, &target);
            for l in &given {
                say(l);
                journal(s, l);
            }
            if given.is_empty() && forge_decide::crossed(forge_os::reading(&target), f).is_some() {
                let (ran, cleared) = make_room(s, &work, &target);
                let (cut, g) = forge_decide::cut_after_room(ran, cleared, grace_used);
                grace_used = g;
                if cut {
                    let c = forge_decide::crossed(forge_os::reading(&target), f).unwrap_or_else(|| "a floor".into());
                    return stop(format!("CUT: {c}; cargo's own process tree was stopped"), CUT);
                }
            }
        }
    };
    guard.release();
    let _ = std::fs::write(target.join(STAMP), forge_os::now().to_string());
    let secs = started.elapsed().as_secs_f32();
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
