//! The door's behaviours on the REAL binary: each case is a project folder with a whole `forge.conf`,
//! the machine file pointed at nothing (tests never read this machine's settings), the memory door's too
//! (admit: its own machine file and ledger per test, so the operator's reserves never decide a test).
//! WARNING: no case here lets cargo build anything: every refusal happens before cargo starts, and the
//! budget case stops cargo at once. A case that built would cost seconds and write a build directory.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A fresh folder under the system temp directory (the RAM disk when tests run through forge).
fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forge-door-{}-{tag}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn conf(dir: &Path, target: &Path, lock: &str, extra: &str) {
    let text = format!(
        "name {}\nworkdir .\ntarget {}\ntemp {}\nlock {lock}\nbudget-s 40\nfloor-disk-mb 0\nfloor-ram-mb 0\nfloor-commit-mb 0\npriority 1\n",
        project(lock),
        target.display(),
        dir.join("tmp").display()
    );
    // Every optional key comes OFF from forge's one list, never a copy here.
    let text = forge_config::fill_machine(&text).unwrap().0;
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
fn bare(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_forge"));
    c.current_dir(dir).env("FORGE_MACHINE_CONF", dir.join("no-machine-file")).env("ADMIT_MACHINE_CONF", dir.join("no-admit-file")).env("ADMIT_LEDGER", dir.join("admit-ledger"));
    for k in forge_config::KEYS.iter().map(|k| forge_config::env_key(k)).chain(["WSLENV", "ADMIT_CORES"].map(String::from)) {
        c.env_remove(k);
    }
    c
}

fn forge(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    bare(dir).args(args).envs(env.iter().copied()).output().unwrap()
}

fn said(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Each test is its own project: its measured need never leaks into another test.
fn project(lock: &str) -> &str {
    lock.rsplit('\\').next().unwrap()
}

/// A test's lock name, which is also its project's name. When the test ends, every state file forge wrote for THIS
/// project (need, growth, free room, crowded mark…) is removed: 2026-12-20, 18 files of past runs lay in the shared
/// temp folder, one set per run, never capped. Only this project's own files, named by it: never another run's.
struct TestLock(String);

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
fn own_state_file(name: &str, stem: &str) -> bool {
    name == stem || name.strip_prefix(stem).is_some_and(|rest| rest.starts_with('_'))
}

fn lock_name(tag: &str) -> TestLock {
    TestLock(format!("{}forge-door-{}-{tag}", if cfg!(windows) { "Local\\" } else { "" }, std::process::id()))
}

/// A finished test leaves none of its state files behind. Red with the `Drop` of `TestLock` removed.
#[test]
fn a_test_project_leaves_no_state_file_behind() {
    let need = {
        let lock = lock_name("leftover");
        let need = forge_os::need_file(project(&lock));
        std::fs::write(&need, "1\n").unwrap();
        std::fs::write(need.with_file_name(format!("{}_growth", need.file_name().unwrap().to_string_lossy())), "1\n").unwrap();
        need
    };
    let stem = need.file_name().unwrap().to_string_lossy().into_owned();
    let left: Vec<_> = std::fs::read_dir(need.parent().unwrap()).unwrap().flatten().filter(|e| own_state_file(&e.file_name().to_string_lossy(), &stem)).collect();
    assert!(!own_state_file("forge-need-forge-door-1-evict-idle", "forge-need-forge-door-1-evict"), "another test's tag starting the same is never touched");
    assert!(!own_state_file("forge-need-forge-door-1-waits", "forge-need-forge-door-1-wait"));
    assert!(left.is_empty(), "left behind: {:?}", left.iter().map(|e| e.file_name()).collect::<Vec<_>>());
}

/// `forge --install`: the new binary lands, the installed one goes aside, every old copy goes away,
/// an unbuilt binary is refused by name (2026-12-10: 7 copies piled up in a release folder).
#[test]
fn install_puts_the_new_binary_in_and_leaves_no_old_copy() {
    let d = scratch("install");
    let target = d.join("target");
    conf(&d, &target, &lock_name("install"), "");
    let file = format!("tool{}", std::env::consts::EXE_SUFFIX);
    let dest = d.join("release");
    std::fs::create_dir_all(target.join("release")).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    let refused = forge(&d, &["--install", "tool", dest.to_str().unwrap()], &[]);
    assert_eq!(refused.status.code(), Some(4), "{}", said(&refused));
    assert!(said(&refused).contains("not built"), "{}", said(&refused));
    std::fs::write(target.join("release").join(&file), "new").unwrap();
    // A source written AFTER the release build: the binary is stale, refused by name (2026-12-17).
    std::fs::create_dir_all(d.join("src")).unwrap();
    let source = d.join("src").join("lib.rs");
    std::fs::write(&source, "// newer").unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::File::options().write(true).open(&source).unwrap().set_modified(later).unwrap();
    let stale = forge(&d, &["--install", "tool", dest.to_str().unwrap()], &[]);
    assert_eq!(stale.status.code(), Some(4), "{}", said(&stale));
    assert!(said(&stale).contains("older than") && said(&stale).contains("lib.rs"), "{}", said(&stale));
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&source).unwrap().set_modified(earlier).unwrap();
    std::fs::write(dest.join(&file), "installed").unwrap();
    let old = format!("tool.old-1{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(dest.join(&old), "older").unwrap();
    std::fs::write(dest.join("keep.txt"), "x").unwrap();
    let o = forge(&d, &["--install", "tool", dest.to_str().unwrap()], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert_eq!(std::fs::read_to_string(dest.join(&file)).unwrap(), "new");
    let mut left: Vec<String> = std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, vec!["keep.txt".to_string(), file.clone()]);
}

#[test]
fn an_unmeasured_build_waits_for_the_running_one_and_the_kernel_wakes_it() {
    let d = scratch("wait");
    let lock = lock_name("wait");
    conf(&d, &d.join("target"), &lock, "");
    let running = forge_os::take_place(&lock, 0, 0, 1).unwrap().expect("the test takes a place first");
    // bare(): its own ledger and no machine file. ⚠️ Never the real ones: 2026-12-17 this child waited at the
    // machine's door for what the real ledger held (its own ancestors among them), forever.
    let mut c = bare(&d);
    c.arg("--version");
    let mut c = c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    use std::io::BufRead;
    let mut err = std::io::BufReader::new(c.stderr.take().unwrap());
    let mut l = String::new();
    err.read_line(&mut l).unwrap();
    assert!(l.contains("waiting for room: 1 build(s) running") && l.contains("an unmeasured amount"), "{l}");
    // It waits on the running build's kernel lock: releasing it is what lets it start, nothing else.
    drop(running);
    // A woken build that never ends says why: what it wrote after its first line (never a bare exit code).
    let mut code = None;
    for _ in 0..250 {
        code = c.try_wait().unwrap();
        if code.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if code.is_none() {
        let _ = c.kill();
        let _ = c.wait();
    }
    let mut rest = String::new();
    let _ = std::io::Read::read_to_string(&mut err, &mut rest);
    assert_eq!(code.and_then(|s| s.code()), Some(0), "the woken build: {rest}");
    assert!(forge_os::read_need(project(&lock)).is_some(), "its first build is its measure");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_measured_build_starts_beside_a_running_one_with_the_jobs_that_fit() {
    let d = scratch("beside");
    let lock = lock_name("beside");
    conf(&d, &d.join("target"), &lock, print_env_runner());
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 1, whole_mb: 1, inside_mb: 0 });
    let running = forge_os::take_place(&lock, 0, 0, 1).unwrap().expect("the test takes a place first");
    let o = forge(&d, &["CARGO_BUILD_JOBS"], &[]);
    drop(running);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{}{out}", said(&o));
    assert!(said(&o).contains("beside 1 build(s)"), "{}", said(&o));
    // `cmd /c set X` prints `X=value`, `printenv X` the value alone.
    let jobs: u32 = out.lines().map(|l| l.trim().trim_start_matches("CARGO_BUILD_JOBS=")).find_map(|v| v.parse().ok()).expect(&out);
    assert!(jobs >= 1 && jobs as usize <= forge_os::places(), "the jobs the arbiter gave: {out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(windows)]
#[test]
fn a_missing_drive_is_refused_by_name() {
    let d = scratch("drive");
    // The first letter from the end of the alphabet that no drive uses on this machine.
    let free = ('D'..='Z').rev().find(|l| !Path::new(&format!("{l}:\\")).exists()).expect("a free drive letter");
    let target = PathBuf::from(format!("{free}:\\cargo-target\\door"));
    conf(&d, &target, &lock_name("drive"), "");
    let o = forge(&d, &["build"], &[]);
    assert_eq!(o.status.code(), Some(4), "{}", said(&o));
    assert!(said(&o).contains(&format!("REFUSED: drive {free}:\\ of {} does not exist", target.display())), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(windows)]
#[test]
fn a_missing_drive_is_brought_back_by_the_machine_command_only_when_memory_allows() {
    let d = scratch("bring");
    let free = ('D'..='Z').rev().find(|l| !Path::new(&format!("{l}:\\")).exists()).expect("a free drive letter");
    let target = PathBuf::from(format!("{free}:\\cargo-target\\door"));
    let mark = d.join("brought");
    conf(&d, &target, &lock_name("bring"), &format!("bring-drive cmd /c mkdir {}", mark.display()));
    // Memory short (the reason Windows took the drive away): never brought back, named.
    let o = forge(&d, &["build"], &[("FORGE_FLOOR_RAM_MB", "999999999")]);
    assert_eq!(o.status.code(), Some(4), "{}", said(&o));
    assert!(!mark.exists() && said(&o).contains("not brought back while memory is short"), "{}", said(&o));
    // Memory there: the command runs, then the drive is checked again (still missing here: refused).
    let o = forge(&d, &["build"], &[]);
    assert_eq!(o.status.code(), Some(4), "{}", said(&o));
    assert!(mark.is_dir(), "bring-drive never ran: {}", said(&o));
    assert!(said(&o).contains("bring-drive: ") && said(&o).contains("still does not exist"), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn eviction_takes_idle_projects_oldest_first_then_refuses_with_4() {
    let d = scratch("evict");
    let root = d.join("builds");
    for (name, bytes) in [("old", 3 << 20), ("recent", 1 << 20)] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("blob"), vec![0u8; bytes]).unwrap();
    }
    std::fs::create_dir_all(root.join("tmp")).unwrap();
    // `old` was last built two days ago, `recent` now (the stamp's mtime is "last built").
    let stamp = |n: &str, ago: u64| {
        let f = std::fs::File::create(root.join(n).join(forge_decide::STAMP)).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(ago)).unwrap();
    };
    stamp("old", 2 * 86_400);
    stamp("recent", 0);
    conf(&d, &root.join("door"), &lock_name("evict"), &format!("evict-root {}\nfloor-disk-mb 999999999", root.display()));
    let o = forge(&d, &["build"], &[]);
    let s = said(&o);
    assert_eq!(o.status.code(), Some(4), "{s}");
    let (a, b) = (s.find("evicted idle old (3 MB)").expect(&s), s.find("evicted idle recent (1 MB)").expect(&s));
    assert!(a < b, "oldest first: {s}");
    assert!(s.contains("nothing idle left to evict"), "{s}");
    assert!(forge_os::only_marker(&root.join("old")) && forge_os::only_marker(&root.join("recent")), "emptied, markers kept");
    assert!(root.join("tmp").is_dir() && root.join("door").is_dir(), "tmp and the project itself are never evicted");
    let _ = std::fs::remove_dir_all(&d);
}

/// `forge --evict-idle` (the machine's memory watcher, no build running, no forge.conf): floors clear =
/// nothing touched; under a floor = idle directories go oldest first, never `tmp`, never one a build holds.
#[test]
fn evict_idle_gives_room_back_with_no_build_and_never_touches_a_held_directory() {
    let d = scratch("evict-idle");
    let root = d.join("builds");
    for n in ["old", "held", "tmp"] {
        std::fs::create_dir_all(root.join(n)).unwrap();
        std::fs::write(root.join(n).join("blob"), vec![1u8; 1 << 20]).unwrap();
    }
    let machine = |floor: &str| {
        let text = format!(
            "target {}/{{name}}\ntemp {}\nlock {}\nbudget-s 40\nfloor-disk-mb {floor}\nfloor-ram-mb 0\nfloor-commit-mb 0\npriority 1\nevict-root {}\n",
            root.display(), d.join("tmp").display(), lock_name("evict-idle"), root.display()
        );
        std::fs::write(d.join("machine.conf"), forge_config::fill_machine(&text).unwrap().0).unwrap();
    };
    let run = || bare(&d).arg("--evict-idle").env("FORGE_MACHINE_CONF", d.join("machine.conf")).output().unwrap();
    machine("0");
    let o = run();
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    let quiet = String::from_utf8_lossy(&o.stdout);
    // Nothing to do goes to STDOUT (the Linux unit drops it: one line a minute), never to the journal (stderr).
    assert!(quiet.contains("floors clear: nothing evicted") && said(&o).is_empty() && root.join("old").is_dir(), "{quiet}");
    let building = forge_os::hold_building(&root.join("held")).unwrap();
    machine("999999999");
    let o = run();
    let s = said(&o);
    assert_eq!(o.status.code(), Some(0), "{s}");
    assert!(s.contains("evicted idle old (1 MB)") && s.contains("kept held: a build holds it"), "{s}");
    assert!(s.contains("nothing idle left to evict"), "{s}");
    assert!(forge_os::only_marker(&root.join("old")), "the idle directory is emptied, its marker kept");
    assert!(root.join("held").join("blob").is_file() && root.join("tmp").join("blob").is_file(), "held and tmp untouched");
    drop(building);
    let _ = std::fs::remove_dir_all(&d);
}

/// PARK (operator, 2026-12-20): an evicted build directory is kept on the park disk first (never its
/// `incremental`), and the next build of that project starts from it instead of rebuilding everything.
#[test]
fn an_evicted_build_directory_is_parked_and_comes_back_at_the_next_build() {
    let d = scratch("park");
    let (root, park) = (d.join("builds"), d.join("park"));
    let lock = lock_name("park");
    let name = project(&lock);
    let dir = root.join(&name);
    std::fs::create_dir_all(dir.join("debug/deps")).unwrap();
    std::fs::create_dir_all(dir.join("debug/incremental")).unwrap();
    std::fs::write(dir.join("debug/deps/a.rlib"), vec![1u8; 1 << 20]).unwrap();
    std::fs::write(dir.join("debug/incremental/x"), [2u8; 10]).unwrap();
    let text = format!(
        "target {}/{{name}}\ntemp {}\nlock {lock}\nbudget-s 40\nfloor-disk-mb 0\nfloor-ram-mb 0\nfloor-commit-mb 0\npriority 1\nevict-root {}\npark {}\npark-max-mb 100\n",
        root.display(), d.join("tmp").display(), root.display(), park.display()
    );
    // The file is completed by the binary itself (`--fill-machine`), as `--install` and the installers do.
    std::fs::write(d.join("machine.conf"), &text).unwrap();
    let o = bare(&d).arg("--fill-machine").arg(d.join("machine.conf")).output().unwrap();
    let filled = std::fs::read_to_string(d.join("machine.conf")).unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(filled.starts_with(&text) && filled.contains("\ncache none\n") && !filled.contains("park none"), "completed wrong: {filled}");
    let again = bare(&d).arg("--fill-machine").arg(d.join("machine.conf")).output().unwrap();
    assert!(String::from_utf8_lossy(&again.stdout).contains("every key written"), "completed twice");
    std::fs::write(d.join("bad.conf"), "temp x\n").unwrap();
    let bad = bare(&d).arg("--fill-machine").arg(d.join("bad.conf")).output().unwrap();
    assert!(bad.status.code() == Some(4) && said(&bad).contains("target, lock, budget-s"), "{}", said(&bad));
    let o = bare(&d).args(["--evict-idle", "all"]).env("FORGE_MACHINE_CONF", d.join("machine.conf")).output().unwrap();
    let s = said(&o);
    assert_eq!(o.status.code(), Some(0), "{s}");
    assert!(s.contains(&format!("parked {name}: 1 files (1 MB) written")) && s.contains(&format!("released idle {name}")), "{s}");
    assert!(park.join(&name).join("debug/deps/a.rlib").is_file() && !park.join(&name).join("debug/incremental").exists(), "parked wrong: {s}");
    assert!(forge_os::only_marker(&dir), "the build directory was not evicted after its park");
    conf(&d, &dir, &lock, &format!("park {}\npark-max-mb 100", park.display()));
    let o = forge(&d, &["--version"], &[]);
    let s = said(&o);
    assert_eq!(o.status.code(), Some(0), "{s}");
    assert!(s.contains("parked build directory restored (1 MB"), "{s}");
    assert!(dir.join("debug/deps/a.rlib").is_file(), "the parked artifact did not come back");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn over_budget_stops_cargo_and_exits_6_with_the_former_message() {
    let d = scratch("budget");
    conf(&d, &d.join("target"), &lock_name("budget"), "budget-s 0");
    let o = forge(&d, &["--version"], &[]);
    assert_eq!(o.status.code(), Some(6), "{}", said(&o));
    assert!(said(&o).contains("OVER BUDGET: cargo --version ran past 0 s; its own process tree was stopped"), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_missing_key_without_a_machine_file_names_the_machine_file() {
    let d = scratch("nomachine");
    std::fs::write(d.join("forge.conf"), "name nomachine\nworkdir .\n").unwrap();
    let o = forge(&d, &["build"], &[]);
    assert_eq!(o.status.code(), Some(4), "{}", said(&o));
    assert!(said(&o).contains("no machine file: write") && said(&o).contains("no-machine-file"), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

/// A command that prints one environment variable followed by the name given as forge's argument.
/// The role this test binary plays when forge runs it as a runner (`eat:<MB>`: commit and touch that much).
const ROLE: &str = "FORGE_TEST_ROLE";

/// Not a test of its own: the body a runner runs (`<this binary> --exact --quiet eater`). Without a role: nothing.
#[test]
fn eater() {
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
    // `cores:<file>`: a job that matters more (rank 2) holds EVERY usable core until `<file>.end` exists.
    if let Ok(r) = std::env::var(ROLE)
        && let Some(mark) = r.strip_prefix("cores:")
    {
        use forge_os::admit;
        let all = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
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
}

/// The memory door (admit) refuses, by name and before anything starts, a build the machine cannot hold:
/// here its floor alone is more than any machine has. Exit 4, the runner never ran.
#[test]
fn the_memory_door_refuses_a_build_the_machine_cannot_hold() {
    let d = scratch("door");
    let lock = lock_name("door");
    conf(&d, &d.join("target"), &lock, print_env_runner());
    let machine = d.join("admit.conf");
    std::fs::write(&machine, "floor-mb 999999999\n").unwrap();
    let o = forge(&d, &["CARGO_BUILD_JOBS"], &[("ADMIT_MACHINE_CONF", machine.to_str().unwrap())]);
    assert_eq!(o.status.code(), Some(4), "{}", said(&o));
    assert!(said(&o).contains("REFUSED by the memory door") && said(&o).contains("999999999 MB floor"), "{}", said(&o));
    assert!(o.stdout.is_empty(), "the runner ran past the door: {}", String::from_utf8_lossy(&o.stdout));
    let _ = std::fs::remove_dir_all(&d);
}

/// A build that hits the ceiling the door gave it failed for want of memory: forge grows its need and starts
/// it again, under a bigger ceiling, and it succeeds. Windows: the kernel's peak keeps the refused try after
/// the exit (Linux reads the hit while the scope lives, Linux CI has no user scope to prove it on).
#[cfg(windows)]
#[test]
fn a_build_that_hits_its_memory_ceiling_grows_its_need_and_starts_again() {
    let d = scratch("hit");
    let lock = lock_name("hit");
    let me = std::env::current_exe().unwrap();
    conf(&d, &d.join("target"), &lock, &format!("runner {} --exact --quiet", me.display()));
    // Measured 300 MB: its ceiling is at most 600 MB, the build takes 700.
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 300, whole_mb: 300, inside_mb: 0 });
    let o = forge(&d, &["eater"], &[(ROLE, "eat:700")]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("OVER ITS MEMORY CEILING: cargo failed at the 600 MB the door gave it; its need is now 1200 MB"), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

/// A runner that applies the ceiling out of forge's sight (WSL) says it hit it by `ceiling-exit`: the need
/// grows and the build starts again, as on a hit forge sees itself. Every system.
#[test]
fn a_runner_that_says_it_hit_its_ceiling_grows_its_need_and_starts_again() {
    let d = scratch("said");
    let lock = lock_name("said");
    let me = std::env::current_exe().unwrap();
    conf(&d, &d.join("target"), &lock, &format!("runner {} --exact --quiet\nceiling-exit 12", me.display()));
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 300, whole_mb: 300, inside_mb: 0 });
    let mark = d.join("said");
    let o = forge(&d, &["eater"], &[(ROLE, &format!("once:{}", mark.display()))]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("its need is now 1200 MB, it starts again"), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

/// A runner sees what forge cannot (a WSL rustc, its tmpfs): its report sets one job's cost and the in-ceiling
/// RAM disk, and replaces a per-job need measured with that disk inside it (08/12/2026: 2 531 MB « a job »,
/// one job, 2 min 50 s). A refused report is said and measures nothing from it.
#[test]
fn a_runner_report_sets_one_jobs_cost_and_its_ram_disk() {
    let d = scratch("report");
    let lock = lock_name("report");
    let me = std::env::current_exe().unwrap();
    conf(&d, &d.join("target"), &lock, &format!("runner {} --exact --quiet", me.display()));
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 2_531, whole_mb: 9_241, inside_mb: 0 });
    let o = forge(&d, &["eater"], &[(ROLE, "report:process-peak-mb 812;ram-disk-mb 2648")]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    let n = forge_os::read_need(project(&lock)).unwrap();
    assert_eq!((n.per_job_mb, n.inside_mb), (812, 2_648), "the runner's report is the measure: {n:?}");
    assert!(n.whole_mb >= 9_241, "the whole never goes down: {n:?}");
    let o = forge(&d, &["eater"], &[(ROLE, "report:swap-mb 3")]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("runner report refused, measured without it: unknown report key: swap-mb"), "{}", said(&o));
    let n = forge_os::read_need(project(&lock)).unwrap();
    assert_eq!((n.per_job_mb, n.inside_mb), (812, 2_648), "a refused report never lowers the need: {n:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The relay (admit priority): a running build holds room a more important job needs. The job asks at the
/// door, the build gives way within a watch turn ("GAVE WAY: ... matters more"), the job runs, and the build
/// starts again by itself after it and ends well.
#[test]
fn a_build_gives_way_to_a_more_important_job_and_starts_again_after_it() {
    let d = scratch("relay");
    let lock = lock_name("relay");
    let me = std::env::current_exe().unwrap();
    conf(&d, &d.join("target"), &lock, &format!("runner {} --exact --quiet", me.display()));
    // A big measure: the build holds GBs, so the margins below outlast what the suite's other tests eat meanwhile.
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 1_500, whole_mb: 1_500, inside_mb: 0 });
    let machine = d.join("admit.conf");
    std::fs::write(&machine, "floor-mb 0\n").unwrap();
    let ledger = d.join("admit-ledger");
    let mark = d.join("yield");
    let build = bare(&d)
        .args(["eater"])
        .env("ADMIT_MACHINE_CONF", &machine)
        .env(ROLE, format!("yield:{}", mark.display()))
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The build is running once its runner wrote the mark (bounded: a test never hangs).
    for _ in 0..500 {
        if mark.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(mark.exists(), "the build never started");
    // All the room but 1 GB: it fits only once the build (ceiling 1.5 GB at least) gave way.
    let ask = Command::new(&me).args(["--exact", "eater", "--quiet", "--nocapture"]).env(ROLE, "ask:1000").env("ADMIT_LEDGER", &ledger).env("ADMIT_MACHINE_CONF", &machine).output().unwrap();
    assert_eq!(ask.status.code(), Some(0), "the important job: {}", said(&ask));
    let o = build.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("GAVE WAY: ai answer matters more"), "{}", said(&o));
    let _ = std::fs::remove_file(forge_os::need_file(project(&lock)));
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-12-20 (pass 1797791380: a bench copy waited 568 ms for a build that looked once a second): the build's
/// loop is woken by a ledger write (an ask to give way IS one), never only at its watch turn. The waiter is
/// given 30 s; a write must end its wait long before.
#[test]
fn a_ledger_write_wakes_a_build_waiting_on_the_ledger_at_once() {
    let d = scratch("ledger-wake");
    let ledger = d.join("admit-ledger");
    std::fs::create_dir_all(&ledger).unwrap();
    let me = std::env::current_exe().unwrap();
    let start = std::time::Instant::now();
    let mut waiter = Command::new(&me).args(["--exact", "eater", "--quiet"]).env(ROLE, "ledger-wait").env("ADMIT_LEDGER", &ledger).spawn().unwrap();
    // Written again and again: the waiter may start watching after the first write (bounded at 5 s).
    let mut n = 0;
    let code = loop {
        if let Some(s) = waiter.try_wait().unwrap() {
            break s.code();
        }
        if start.elapsed() > std::time::Duration::from_secs(5) {
            let _ = waiter.kill();
            panic!("a ledger write never woke the waiter (still waiting after 5 s of writes)");
        }
        n += 1;
        std::fs::write(ledger.join(format!("w{n}")), "").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(code, Some(0));
    let _ = std::fs::remove_dir_all(&d);
}

/// 2026-12-13: a build with no room WAITS at the door (its wait reported to the caller that times it), then
/// starts by itself once the room comes back, and ends well; never refused, never cut by its budget.
#[test]
fn a_build_with_no_room_waits_at_the_door_and_starts_when_the_room_comes_back() {
    let d = scratch("waits");
    let lock = lock_name("waits");
    let me = std::env::current_exe().unwrap();
    conf(&d, &d.join("target"), &lock, &format!("runner {} --exact --quiet", me.display()));
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 1_500, whole_mb: 1_500, inside_mb: 0 });
    let machine = d.join("admit.conf");
    std::fs::write(&machine, "floor-mb 0\n").unwrap();
    let ledger = d.join("admit-ledger");
    let (mark, report) = (d.join("held"), d.join("waits"));
    let mut holder = Command::new(&me).args(["--exact", "eater", "--quiet"]).env(ROLE, format!("hold:1000:{}", mark.display())).env("ADMIT_LEDGER", &ledger).env("ADMIT_MACHINE_CONF", &machine).spawn().unwrap();
    // Bounded wait for a file with something in it (the mark: being there is enough). A test never hangs.
    let seen = |p: &Path, empty_ok: bool| {
        for _ in 0..500 {
            if std::fs::metadata(p).is_ok_and(|m| empty_ok || m.len() > 0) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    };
    assert!(seen(&mark, true), "the holder never started");
    let build = bare(&d).args(["eater"]).env("ADMIT_MACHINE_CONF", &machine).env("ADMIT_WAIT_REPORT", &report).stderr(std::process::Stdio::piped()).spawn().unwrap();
    assert!(seen(&report, false), "the build never waited at the door");
    std::fs::write(format!("{}.end", mark.display()), "").unwrap();
    assert_eq!(holder.wait().unwrap().code(), Some(0));
    let o = build.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("not admitted yet"), "{}", said(&o));
    let r = std::fs::read_to_string(&report).unwrap();
    assert!(r.starts_with("wait ") && r.contains("\ndone "), "{r:?}");
    let _ = std::fs::remove_file(forge_os::need_file(project(&lock)));
    let _ = std::fs::remove_dir_all(&d);
}

/// Cores through the same door (admit DESIGN.md section 10): a build declares its jobs as cores, waits while a job that
/// matters more holds them all (never a failure, never make-room), then starts with what the door gave in
/// CARGO_BUILD_JOBS, the door's number, never forge's own.
#[test]
fn a_build_declares_its_cores_waits_for_them_and_cargo_gets_the_doors_count() {
    let d = scratch("cores");
    let lock = lock_name("cores");
    let me = std::env::current_exe().unwrap();
    conf(&d, &d.join("target"), &lock, &format!("runner {} --exact --quiet", me.display()));
    // ONE run writes both variables. ⚠️ Never two runs compared: the first measures the project's need, so the
    // second asks another job count (seen: 10, then 12).
    let seen_env = d.join("cores-env");
    let o = forge(&d, &["eater"], &[(ROLE, &format!("cores-env:{}", seen_env.display()))]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    let out = std::fs::read_to_string(&seen_env).expect("the runner never wrote its environment");
    let var = |k: &str| out.lines().find_map(|l| l.strip_prefix(&format!("{k}=")).filter(|v| !v.is_empty()).map(str::to_string));
    let given = var("ADMIT_CORES").expect("the build was given no cores");
    assert!(given.parse::<u32>().is_ok_and(|n| n >= 1), "{given}");
    assert_eq!(var("CARGO_BUILD_JOBS").as_deref(), Some(given.as_str()), "cargo must run the door's count");
    // Every core held by a job that matters more: the build waits, then starts at the holder's end.
    let mark = d.join("cores-held");
    let ledger = d.join("admit-ledger");
    let mut holder = Command::new(&me).args(["--exact", "eater", "--quiet"]).env(ROLE, format!("cores:{}", mark.display())).env("ADMIT_LEDGER", &ledger).env("ADMIT_MACHINE_CONF", d.join("no-admit-file")).env_remove("ADMIT_CORES").spawn().unwrap();
    for _ in 0..500 {
        if mark.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(mark.exists(), "the holder never started");
    // The door's own wait report says the build is waiting: no guessed delay (a test never sleeps on a hope).
    let report = d.join("cores-wait");
    let build = bare(&d).args(["eater"]).env_remove(ROLE).env(forge_os::admit::WAIT_REPORT_VAR, &report).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    for _ in 0..500 {
        if std::fs::metadata(&report).is_ok_and(|m| m.len() > 0) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(std::fs::metadata(&report).is_ok_and(|m| m.len() > 0), "the build never waited at the door for the held cores");
    std::fs::write(format!("{}.end", mark.display()), "").unwrap();
    assert_eq!(holder.wait().unwrap().code(), Some(0));
    let o = build.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("waiting for cores"), "the build never waited for the held cores: {}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

fn print_env_runner() -> &'static str {
    if cfg!(windows) { "runner cmd /c set" } else { "runner printenv" }
}

/// The RAM-disk growth of a project is what ITS target grew by: 0 is a measure (a runner writing elsewhere), a
/// neighbour writing to the same disk never counts (20/12/2026: the drive's free space kept 2 332 MB for a 283 MB
/// target, `forge test` of built binaries asked 5 125 MB), and it never goes down.
#[test]
fn a_ram_disk_growth_is_this_targets_own_never_a_neighbours_and_never_lowered() {
    let p = format!("door-disk-{}", std::process::id());
    let root = std::env::temp_dir().join(&p);
    let (target, neighbour) = (root.join("target"), root.join("neighbour"));
    std::fs::create_dir_all(&target).unwrap();
    std::fs::create_dir_all(&neighbour).unwrap();
    let mb = |d: &std::path::Path, name: &str, n: usize| std::fs::write(d.join(name), vec![1u8; n * 1024 * 1024]).unwrap();
    let before = forge_os::tree_mb(&target);
    forge_os::record_own_growth(&p, &target, before);
    assert_eq!(forge_os::read_disk_need(&p), Some(0), "a zero growth left unmeasured");
    let before = forge_os::tree_mb(&target);
    mb(&neighbour, "other.rlib", 6);
    mb(&target, "own.rlib", 3);
    forge_os::record_own_growth(&p, &target, before);
    assert_eq!(forge_os::read_disk_need(&p), Some(3), "a neighbour's writes counted as this build's growth");
    let before = forge_os::tree_mb(&target);
    mb(&target, "small.rlib", 1);
    forge_os::record_own_growth(&p, &target, before);
    assert_eq!(forge_os::read_disk_need(&p), Some(3), "a small build lowered the growth");
    let _ = std::fs::remove_file(forge_os::need_file(&format!("{p}.growth")));
    let _ = std::fs::remove_dir_all(&root);
}

/// A measured need survives a reboot (Arch's /tmp is a tmpfs: every need was lost when the bench VM restarted).
#[test]
fn a_measured_need_is_kept_where_a_reboot_does_not_empty_it() {
    let f = forge_os::need_file("door-reboot");
    if cfg!(unix) {
        assert!(f.starts_with("/var/tmp"), "{}", f.display());
    } else {
        assert!(f.starts_with(std::env::temp_dir()), "{}", f.display());
    }
}

/// On true memory exhaustion the kernel kills the BUILD first, never the human's programs (forge-os `start`).
#[cfg(target_os = "linux")]
#[test]
fn the_build_is_the_kernels_first_victim_on_memory_exhaustion() {
    let d = scratch("oom");
    conf(&d, &d.join("target"), &lock_name("oom"), "runner cat");
    let o = forge(&d, &["/proc/self/oom_score_adj"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "1000", "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_runner_replaces_cargo_and_is_told_the_lock_is_held() {
    let d = scratch("runner");
    let lock = lock_name("runner");
    conf(&d, &d.join("target"), &lock, print_env_runner());
    let o = forge(&d, &["FORGE_LOCK_HELD"], &[]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{}{out}", said(&o));
    assert!(out.contains(lock.as_str()), "the runner must see the lock its parent holds: {out}");
    if cfg!(windows) {
        let o = forge(&d, &["WSLENV"], &[]);
        let out = String::from_utf8_lossy(&o.stdout);
        for v in ["FORGE_LOCK_HELD", "CARGO_BUILD_JOBS"] {
            assert!(out.split(['=', ':', '\r', '\n']).any(|e| e == v), "WSLENV must carry {v} across WSL: {out}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn make_room_runs_before_a_floor_refusal_and_is_named() {
    let d = scratch("room");
    let made = d.join("made");
    let mkdir = if cfg!(windows) { format!("cmd /c mkdir {}", made.display()) } else { format!("mkdir {}", made.display()) };
    conf(&d, &d.join("target"), &lock_name("room"), &format!("floor-disk-mb 999999999999\nmake-room {mkdir}"));
    let o = forge(&d, &["build"], &[]);
    assert_eq!(o.status.code(), Some(4), "{}", said(&o));
    assert!(made.is_dir(), "make-room never ran: {}", said(&o));
    assert!(said(&o).contains("make-room: ") && said(&o).contains("make-room did not clear it"), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_unknown_key_is_refused_with_4() {
    let d = scratch("conf");
    conf(&d, &d.join("target"), &lock_name("conf"), "jobs 4");
    let o = forge(&d, &["build"], &[]);
    assert_eq!(o.status.code(), Some(4), "{}", said(&o));
    assert!(said(&o).contains("unknown key \"jobs\""), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

/// `forge --hold-lock` run as WSL's cargo wrapper runs it: stdin a pipe, the first line read.
fn hold(d: &Path, held_by: Option<&str>, stdin: std::process::Stdio) -> std::process::Child {
    let mut c = bare(d);
    c.arg("--hold-lock").env("FORGE_MACHINE_CONF", d.join("machine.conf")).env_remove("FORGE_LOCK_HELD");
    if let Some(n) = held_by {
        c.env("FORGE_LOCK_HELD", n);
    }
    c.stdin(stdin).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap()
}

fn first_line(c: &mut std::process::Child) -> String {
    use std::io::BufRead;
    let mut l = String::new();
    std::io::BufReader::new(c.stdout.as_mut().unwrap()).read_line(&mut l).unwrap();
    l.trim().to_string()
}

/// ⚠️ Unknown memory = no room: every build alone on 1 job, and one waiting beside another waits for ever
/// (CI macOS, 06/12/2026: /proc/meminfo absent, the side-by-side test hung). Every supported OS MUST say it.
#[test]
fn memory_is_known_on_every_supported_os() {
    let left = forge_os::memory_left(forge_os::reading(&std::env::temp_dir()));
    assert!(left.is_some_and(|m| m > 0), "memory left unknown on this OS ({left:?}): the arbiter would have no room");
}

#[test]
fn hold_lock_holds_until_stdin_closes_and_believes_a_claim_only_while_held() {
    let d = scratch("hold");
    let lock = lock_name("hold");
    std::fs::write(d.join("machine.conf"), format!("lock {lock}\n")).unwrap();
    let mut holder = hold(&d, None, std::process::Stdio::piped());
    let said = first_line(&mut holder);
    let held = forge_os::running(&lock, None);
    assert_eq!(held.len(), 1, "a place must be held while stdin is open");
    // The wrapper runs cargo with the jobs the arbiter gave, read from this line (never a fixed number).
    assert_eq!(said, format!("HELD {}", held[0].jobs), "HELD names the jobs of the place taken");
    assert!(held[0].jobs >= 1);
    let place = forge_os::place_name(&lock, held[0].index);
    // A child of the holder: told the place is held, it must NOT wait (deadlock) and must not take another.
    let mut child = hold(&d, Some(&place), std::process::Stdio::null());
    assert_eq!(first_line(&mut child), "HELD (by forge)");
    assert_eq!(child.wait().unwrap().code(), Some(0));
    drop(holder.stdin.take());
    assert_eq!(holder.wait().unwrap().code(), Some(0));
    assert!(forge_os::running(&lock, None).is_empty(), "stdin closed: the place must be released");
    // A stale claim (nobody holds that place) is not believed: a place is taken.
    let mut stale = hold(&d, Some(&place), std::process::Stdio::piped());
    assert!(first_line(&mut stale).starts_with("HELD "), "a stale claim takes a place of its own");
    assert_eq!(forge_os::running(&lock, None).len(), 1, "a stale claim must still take a place");
    drop(stale.stdin.take());
    assert_eq!(stale.wait().unwrap().code(), Some(0));
    let _ = std::fs::remove_dir_all(&d);
}

/// A runner that prints at once, then lives far longer than any bound here (no build, no network).
fn long_runner(d: &Path) -> (String, String) {
    if cfg!(windows) {
        ("runner ping -n 60".into(), "127.0.0.1".into())
    } else {
        std::fs::write(d.join("started"), "started\n").unwrap();
        ("runner tail -n +1 -f".into(), d.join("started").display().to_string())
    }
}

#[test]
fn killing_forge_stops_its_build_tree() {
    use std::io::Read;
    let d = scratch("killed");
    let (runner, arg) = long_runner(&d);
    conf(&d, &d.join("target"), &lock_name("killed"), &runner);
    let mut c = bare(&d);
    let mut f = c.arg(&arg).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
    // The build shares forge's stdout: its first byte proves it runs; EOF proves every holder is gone.
    let mut out = f.stdout.take().unwrap();
    let mut first = [0u8; 1];
    assert_eq!(out.read(&mut first).unwrap(), 1, "the build never started");
    // The hardest death, uncatchable (SIGKILL on Unix, TerminateProcess on Windows): nothing runs in forge.
    f.kill().unwrap();
    let _ = f.wait();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = out.read_to_end(&mut Vec::new());
        let _ = tx.send(());
    });
    // A BOUND, not a wait: the kernel wakes the reader the moment the last holder dies.
    assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(), "forge was killed but its build still runs (orphaned)");
    let _ = std::fs::remove_dir_all(&d);
}

/// Every forge these tests start goes through `bare()`: its own ledger, no machine file, no inherited lock or
/// cores. 2026-12-17: one test built its child by hand, met the machine's real door and waited forever.
#[test]
fn every_forge_a_test_starts_is_bare() {
    let src = include_str!("door.rs");
    let starts = src.matches(concat!("CARGO_BIN_", "EXE_forge")).count();
    assert_eq!(starts, 1, "a test starts forge outside bare(): its door would be the machine's");
}
