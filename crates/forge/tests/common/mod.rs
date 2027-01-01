//! What every test file of forge shares: a bare forge in its own folder, and the role a runner plays.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A test's own folder, removed when the test ends, passed or not (2026-12-23: every red test left its own behind).
pub struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh folder under the system temp directory (the RAM disk when tests run through forge).
pub fn scratch(tag: &str) -> Scratch {
    let d = std::env::temp_dir().join(format!("forge-door-{}-{tag}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Scratch(d)
}

pub fn conf(dir: &Path, target: &Path, lock: &str, extra: &str) {
    let text = format!(
        "name {}\nworkdir .\ntarget {}\ntemp {}\nlock {lock}\nbudget-s 40\nfloor-disk-mb 0\nfloor-commit-mb 0\npriority 1\n",
        project(lock),
        target.display(),
        dir.join("tmp").display()
    );
    // Every optional key comes OFF from forge's one list, never a copy here.
    let text = forge_config::fill_machine(&text).unwrap().text;
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    for e in extra.lines() {
        let key = e.split_whitespace().next().unwrap();
        lines.retain(|l| l.split_whitespace().next() != Some(key));
        lines.push(e.to_string());
    }
    std::fs::write(dir.join("forge.conf"), lines.join("\n") + "\n").unwrap();
}

/// The forge under test, in `dir`, on a BARE machine: no machine file, none of the caller's settings.
/// ⚠️ WSLENV too (it names FORGE_LOCK_HELD, 06/12/2026); EVERY key, never a list: FORGE_NAME of the mutation bench went in (22/12).
pub fn bare(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_forge"));
    // The machine's one memory reserve, off: what the machine running the tests holds never decides them.
    std::fs::write(dir.join("no-admit-file"), "floor-mb 0\n").unwrap();
    c.current_dir(dir).env("FORGE_MACHINE_CONF", dir.join("no-machine-file")).env("ADMIT_MACHINE_CONF", dir.join("no-admit-file")).env("ADMIT_LEDGER", dir.join("admit-ledger"));
    for k in forge_config::KEYS.iter().map(|k| forge_config::env_key(k)).chain(["WSLENV", "ADMIT_CORES"].map(String::from)) {
        c.env_remove(k);
    }
    // ⚠️ The cargo found first is the test's own (own-cargo/cargo): no case builds anything, each only needs a cargo that
    // answers. This machine's may be tools/cargo-lock.sh, which starts the INSTALLED forge: a test judges the one just
    // built, never the one it is about to replace (2027-01-01). A committed file, never written here: a script just
    // written cannot be run while a neighbour test forks (« text file busy »).
    #[cfg(unix)]
    {
        let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/own-cargo");
        let path = std::env::var_os("PATH").unwrap_or_default();
        c.env("PATH", std::env::join_paths(std::iter::once(own).chain(std::env::split_paths(&path))).unwrap());
    }
    c
}

pub fn forge(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    bare(dir).args(args).envs(env.iter().copied()).output().unwrap()
}

pub fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Each test is its own project: its measured need never leaks into another test.
pub fn project(lock: &str) -> &str {
    lock.rsplit('\\').next().unwrap()
}

/// A test's lock name, which is also its project's name. When the test ends, every state file forge wrote for THIS
/// project (place notes, need, growth, free room, crowded mark…) is removed: 2026-12-20, 18 files of past runs lay in the shared
/// temp folder, one set per run, never capped. Only this project's own files, named by it: never another run's.
pub struct TestLock(pub String);

impl std::ops::Deref for TestLock {
    type Target = String;
    fn deref(&self) -> &String {
        &self.0
    }
}

impl std::fmt::Display for TestLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Drop for TestLock {
    fn drop(&mut self) {
        forge_os::forget_notes(&self.0);
        let need = forge_os::need_file(project(&self.0));
        let (Some(dir), Some(stem)) = (need.parent(), need.file_name().map(|n| n.to_string_lossy().into_owned())) else { return };
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if own_state_file(&e.file_name().to_string_lossy(), &stem) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// A state file of the project named `stem`: the need itself, or a sibling forge names `<project>.<what>` (written
/// `_<what>`). Never a prefix alone: tags `evict` and `evict-idle`, `wait` and `waits` run side by side.
pub fn own_state_file(name: &str, stem: &str) -> bool {
    name == stem || name.strip_prefix(stem).is_some_and(|rest| rest.starts_with('_'))
}

pub fn lock_name(tag: &str) -> TestLock {
    TestLock(format!("{}forge-door-{}-{tag}", if cfg!(windows) { "Local\\" } else { "" }, std::process::id()))
}

/// A command that prints one environment variable followed by the name given as forge's argument.
/// The role this test binary plays when forge runs it as a runner (`eat:<MB>`: commit and touch that much).
pub const ROLE: &str = "FORGE_TEST_ROLE";

/// The body of each test file's `eater`, never a test of its own: what a runner runs (`<this binary> --exact --quiet eater`). Without a role: nothing.
pub fn play_role() {
    // `yield:<file>`: the first run holds its room until forge stops it; the next one succeeds.
    if let Ok(r) = std::env::var(ROLE)
        && let Some(mark) = r.strip_prefix("yield:")
    {
        if std::fs::metadata(mark).is_err() {
            std::fs::write(mark, "").unwrap();
            std::thread::sleep(std::time::Duration::from_secs(60));
            std::process::exit(9);
        }
        return;
    }
    // `ledger-wait`: waits for a ledger change (`ADMIT_LEDGER`) at most 30 s, then exits 0.
    if std::env::var(ROLE).is_ok_and(|r| r == "ledger-wait") {
        forge_os::TreeGuard::wait_ledger_change(std::time::Duration::from_secs(30));
        std::process::exit(0);
    }
    // `ask:<MB>`: a job that matters more (priority 2) asks the door for all the room but <MB>, then exits 0.
    if let Ok(r) = std::env::var(ROLE)
        && let Some(spare) = r.strip_prefix("ask:")
    {
        use forge_os::admit;
        let left = admit::memory_left_mb().expect("memory left readable");
        let want = left - spare.parse::<u64>().unwrap();
        let req = admit::Request { name: "ai answer", max_mb: want, wait: true, priority: 2, ..Default::default() };
        let me = std::env::current_exe().unwrap();
        match admit::run(&req, &me, |c| {
            c.args(["--exact", "eater", "--quiet"]).env(ROLE, "");
        }) {
            Ok(mut j) => std::process::exit(if j.wait().unwrap().success() { 0 } else { 1 }),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        }
    }
    // `hold:<MB>:<file>`: a job that matters more holds all the room but <MB> until `<file>.end` exists.
    if let Ok(r) = std::env::var(ROLE)
        && let Some((spare, mark)) = r.strip_prefix("hold:").and_then(|r| r.split_once(':'))
    {
        use forge_os::admit;
        let want = admit::memory_left_mb().expect("memory left readable") - spare.parse::<u64>().unwrap();
        let req = admit::Request { name: "held room", max_mb: want, wait: true, priority: 2, ..Default::default() };
        let me = std::env::current_exe().unwrap();
        match admit::run(&req, &me, |c| {
            c.args(["--exact", "eater", "--quiet"]).env(ROLE, format!("held:{mark}"));
        }) {
            Ok(mut j) => std::process::exit(if j.wait().unwrap().success() { 0 } else { 1 }),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        }
    }
    // `cores:<file>`: a job that matters more (rank 2) holds EVERY usable core until `<file>.end` exists;
    // `cores-but-one:<file>`: every core but one.
    if let Ok(r) = std::env::var(ROLE)
        && let Some((left, mark)) = r.strip_prefix("cores:").map(|m| (0, m)).or(r.strip_prefix("cores-but-one:").map(|m| (1, m)))
    {
        use forge_os::admit;
        let all = std::thread::available_parallelism().map_or(1, |n| n.get() as u32) - left;
        let req = admit::Request { name: "held cores", max_mb: 64, priority: 2, cores: Some((all, all)), ..Default::default() };
        let me = std::env::current_exe().unwrap();
        match admit::run(&req, &me, |c| {
            c.args(["--exact", "eater", "--quiet"]).env(ROLE, format!("held:{mark}"));
        }) {
            Ok(mut j) => std::process::exit(if j.wait().unwrap().success() { 0 } else { 1 }),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        }
    }
    // `cores-env:<file>`: the runner writes the cores the door gave it (ADMIT_CORES, CARGO_BUILD_JOBS) to <file>.
    if let Ok(r) = std::env::var(ROLE)
        && let Some(file) = r.strip_prefix("cores-env:")
    {
        let v = |k: &str| std::env::var(k).unwrap_or_default();
        std::fs::write(file, format!("ADMIT_CORES={}\nCARGO_BUILD_JOBS={}\n", v("ADMIT_CORES"), v("CARGO_BUILD_JOBS"))).unwrap();
        return;
    }
    // `held:<file>`: writes <file>, then ends once `<file>.end` exists (bounded: a test never hangs).
    if let Ok(r) = std::env::var(ROLE)
        && let Some(mark) = r.strip_prefix("held:")
    {
        std::fs::write(mark, "").unwrap();
        for _ in 0..1500 {
            if std::fs::metadata(format!("{mark}.end")).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::process::exit(9);
    }
    // `report:<text>`: the runner writes <text> (`;` = new line) where FORGE_REPORT says, then succeeds.
    if let Ok(r) = std::env::var(ROLE)
        && let Some(text) = r.strip_prefix("report:")
    {
        std::fs::write(std::env::var(forge_os::REPORT_VAR).expect("forge names the report file"), text.replace(';', "\n")).unwrap();
        return;
    }
    // `once:<file>`: the runner says « hit my ceiling » (exit 12) the first time, then succeeds.
    if let Ok(r) = std::env::var(ROLE)
        && let Some(mark) = r.strip_prefix("once:")
        && std::fs::write(mark, "").is_ok()
        && std::fs::metadata(format!("{mark}.again")).is_err()
    {
        std::fs::write(format!("{mark}.again"), "").unwrap();
        std::process::exit(12);
    }
    // ... and the turn that succeeds reports the lines of `<file>.report`, when the case wrote one.
    if let Ok(r) = std::env::var(ROLE)
        && let Some(mark) = r.strip_prefix("once:")
        && let Ok(text) = std::fs::read_to_string(format!("{mark}.report"))
    {
        std::fs::write(std::env::var(forge_os::REPORT_VAR).expect("forge names the report file"), text).unwrap();
    }
    if let Ok(r) = std::env::var(ROLE)
        && let Some(mb) = r.strip_prefix("eat:")
    {
        let mb: usize = mb.parse().unwrap();
        let mut v: Vec<u8> = Vec::new();
        if v.try_reserve_exact(mb << 20).is_err() {
            std::process::exit(3);
        }
        v.resize(mb << 20, 1);
        assert_eq!(v[v.len() / 2], 1);
    }
    // Holds the first number of MB, then asks the second until the kernel gives them (DECLARED bound 15 s: its owner
    // looks once a second).
    if let Ok(r) = std::env::var(ROLE)
        && let Some((held, more)) = r.strip_prefix("press:").and_then(|r| r.split_once(':'))
    {
        let held = vec![1u8; held.parse::<usize>().unwrap() << 20];
        let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut v: Vec<u8> = Vec::new();
        while v.try_reserve_exact(more.parse::<usize>().unwrap() << 20).is_err() {
            if std::time::Instant::now() > until {
                std::process::exit(3);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(held[held.len() / 2], 1);
    }
}

pub fn print_env_runner() -> &'static str {
    if cfg!(windows) { "runner cmd /c set" } else { "runner printenv" }
}
