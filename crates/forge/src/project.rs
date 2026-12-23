//! The project a command is for: its settings found and read, its sources, its journal, its status.
use super::*;

/// The newest Rust source of the project under `dir` (`.rs`, `Cargo.toml`, `Cargo.lock`), hidden folders and
/// `target` skipped: what a release build must be younger than (`forge_decide::stale_install`).
pub(crate) fn newest_source(dir: &Path, ms: &dyn Fn(std::io::Result<std::fs::Metadata>) -> Option<u128>, newest: &mut Option<(u128, String)>) {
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

pub(crate) fn find_conf(start: &Path) -> Option<PathBuf> {
    start.ancestors().map(|d| d.join("forge.conf")).find(|p| p.is_file())
}

/// The machine file's text, or `(empty, Some(where it was looked for))` when absent.
pub(crate) fn machine_file() -> Result<(String, Option<String>), String> {
    let machine_path = std::env::var_os("FORGE_MACHINE_CONF").map(PathBuf::from).or_else(|| forge_os::own_exe().ok().and_then(|e| e.parent().map(|d| d.join(MACHINE_FILE))));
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
pub(crate) fn hold_lock() -> i32 {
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

pub(crate) fn load(args: &mut Vec<String>) -> Result<(PathBuf, Settings), String> {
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
    let mut text = std::fs::read_to_string(&conf).map_err(|e| format!("REFUSED: {} unreadable ({e})", conf.display()))?;
    let linux = args.first().is_some_and(|a| a == LINUX_FLAG);
    if linux {
        args.remove(0);
        text = forge_config::linux_project(&text)?;
    }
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
    let mut s = match forge_config::checkout_name(&s.name, linked.as_deref(), std::env::var("FORGE_NAME").ok().as_deref()) {
        Some(own) => {
            forge_config::parse_named(&text, &machine, &|k| std::env::var(k).ok(), &own).map_err(tell)?
        }
        None => s,
    };
    if linux {
        // Its own directory, declared after each build: never given back under it.
        s.needs.push(forge_config::linux_lease(&s.name));
    }
    Ok((conf, s))
}

pub(crate) fn cache_fingerprint(work: &Path) -> String {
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

pub(crate) fn journal(s: &Settings, line: &str) {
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

pub(crate) fn status(conf: &Path, s: &Settings) -> i32 {
    let r = forge_os::reading(Path::new(&s.target));
    println!("project {} ({})", s.name, conf.display());
    println!("target {} | temp {} | lock {} | budget {} s", s.target, s.temp, s.lock, s.budget_s);
    println!("left: drive {:?} MB, RAM {:?} MB, commit {:?} MB | floors {}/{}/{}", r.disk_mb, r.ram_mb, r.commit_mb, s.floor_disk_mb, forge_os::ram_floor_mb(), s.floor_commit_mb);
    if let Some(root) = s.evict_root.as_deref() {
        let mut i = idle(Path::new(root));
        i.sort_by_key(|x| x.last_built);
        for x in i {
            println!("  {} last built {} s ago", x.name, forge_os::now().saturating_sub(x.last_built));
        }
    }
    println!("need on this machine: {}", forge_os::read_need(&s.name).map_or("not measured yet (builds alone)".into(), |n| format!("{} MB a job, {} MB at most", n.per_job_mb, n.whole_mb)));
    println!("cargo outside forge: {}", if door_is_set() { "refused" } else { "NOT refused" });
    let run = forge_os::running(&s.lock, None);
    println!("{} build(s) running (at most {}, one per core)", forge_os::building(run.clone()).len(), forge_os::places());
    for r in run {
        println!("  {}", r.said(forge_os::now_ms()));
    }
    0
}
