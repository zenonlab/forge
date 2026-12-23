//! What a build asks the memory door, on the REAL binary: a build with nothing to recompile never asks a whole
//! compilation's memory, and two builds of one project follow each other at once (2026-12-22: `forge test` of
//! binaries already built asked 3 858 MB, waited behind a mutation bench, and a bench step was cut at its limit).

mod common;
use common::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Never a test of its own: what the runner of these cases runs (`play_role`).
#[test]
fn eater() {
    play_role();
}

/// A project with one source, whose runner is this test binary playing the role each case gives it.
fn runner_project(tag: &str, extra: &str) -> (PathBuf, TestLock) {
    let (d, lock) = (scratch(tag), lock_name(tag));
    let me = std::env::current_exe().unwrap();
    std::fs::write(d.join("lib.rs"), "// a source\n").unwrap();
    conf(&d, &d.join("t"), &lock, &format!("runner {} --exact --quiet\n{extra}", me.display()));
    (d, lock)
}

const NOTHING: &str = "report:process-peak-mb 40;rebuilt-units 0";
/// More than any machine has: a build that asks it is refused or waits, never admitted at its size.
const HUGE: forge_decide::Need = forge_decide::Need { per_job_mb: 9_999_999, whole_mb: 9_999_999, inside_mb: 0 };

/// The second build of unchanged sources asks what such a build took; a newer source asks the compilation's
/// memory again. Sabotage: `nothing_to_rebuild` always false (the second build then waits to its limit, code 3).
#[test]
fn a_build_with_nothing_to_recompile_never_asks_a_compilations_memory() {
    let (d, lock) = runner_project("idle", "");
    // The door's one limit, short: the case that must NOT fit gives up at once.
    std::fs::write(d.join("no-admit-file"), "wait-limit-s 1\n").unwrap();
    let first = forge(&d, &["eater"], &[(ROLE, NOTHING)]);
    assert_eq!(first.status.code(), Some(0), "{}", said(&first));
    let idle = forge_os::read_need(&forge_os::idle_name(project(&lock)));
    assert!(idle.is_some(), "an idle build measures the idle need: {}", said(&first));
    assert_eq!(forge_os::read_need(project(&lock)), None, "never the full one");
    assert!(said(&first).contains("rebuilt: nothing (said by the runner)"), "{}", said(&first));

    forge_os::write_need(project(&lock), HUGE);
    let second = forge(&d, &["eater"], &[(ROLE, NOTHING)]);
    assert_eq!(second.status.code(), Some(0), "nothing to recompile: {}", said(&second));
    assert!(said(&second).contains("nothing to recompile"), "{}", said(&second));
    assert_eq!(forge_os::read_need(project(&lock)), Some(HUGE), "the full need is left alone");

    // A source written after the last build: a compilation again, at its own need.
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    std::fs::File::options().write(true).open(d.join("lib.rs")).unwrap().set_modified(later).unwrap();
    let third = forge(&d, &["eater"], &[(ROLE, NOTHING)]);
    assert_ne!(third.status.code(), Some(0), "a newer source asks the full need: {}", said(&third));
    assert!(!said(&third).contains("nothing to recompile"), "{}", said(&third));
    let _ = std::fs::remove_dir_all(&d);
}

/// A runner's build zone lives under a door lease (`needs`): the lease gone, the zone has to be read back, so the full
/// need is asked at once. 2026-12-23: asked as idle, the build was stopped, then started again (6 s lost). Sabotage:
/// `artifacts_present` believing every runner.
#[test]
fn a_build_whose_needed_lease_is_gone_asks_the_full_need_at_once() {
    let (d, lock) = runner_project("lease-gone", "needs a zone nobody holds");
    let first = forge(&d, &["eater"], &[(ROLE, NOTHING)]);
    assert_eq!(first.status.code(), Some(0), "{}", said(&first));
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 200, whole_mb: 2_000, inside_mb: 0 });
    let second = forge(&d, &["eater"], &[(ROLE, NOTHING)]);
    assert_eq!(second.status.code(), Some(0), "{}", said(&second));
    assert!(!said(&second).contains("nothing to recompile as far"), "{}", said(&second));
    let _ = std::fs::remove_dir_all(&d);
}

/// What a zone given back weighs is asked from the first turn: here more than any machine has, so the build is refused
/// instead of starting under a ceiling the zone alone fills (2026-12-23). The same project that needs no door job starts.
/// Sabotage: `with_read_back` left out of the ceiling asked.
#[test]
fn a_zone_to_read_back_weighs_in_the_first_ceiling_asked() {
    const ZONE: &str = "report:process-peak-mb 40;ram-disk-mb 9999999;ram-disk-free-mb 9999999;rebuilt-units 2";
    for (tag, extra, starts) in [("back-gone", "needs a zone nobody holds", false), ("back-none", "", true)] {
        let (d, _lock) = runner_project(tag, extra);
        std::fs::write(d.join("no-admit-file"), "wait-limit-s 1\n").unwrap();
        let first = forge(&d, &["eater"], &[(ROLE, ZONE)]);
        assert_eq!(first.status.code(), Some(0), "{tag}: {}", said(&first));
        let second = forge(&d, &["eater"], &[(ROLE, ZONE)]);
        assert_eq!(second.status.code() == Some(0), starts, "{tag}: {}", said(&second));
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The guess was wrong: stopped at the idle ceiling, it starts again with the full need, which is not grown.
#[test]
fn an_idle_build_stopped_at_its_ceiling_starts_again_with_the_full_need() {
    let (d, lock) = runner_project("idle-hit", "ceiling-exit 12");
    let full = forge_decide::Need { per_job_mb: 200, whole_mb: 2_000, inside_mb: 0 };
    assert_eq!(forge(&d, &["eater"], &[(ROLE, NOTHING)]).status.code(), Some(0));
    forge_os::write_need(project(&lock), full);
    let mark = d.join("hit");
    let o = forge(&d, &["eater"], &[(ROLE, &format!("once:{}", mark.display()))]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("OVER ITS IDLE CEILING"), "{}", said(&o));
    assert_eq!(forge_os::read_need(project(&lock)).map(|n| n.whole_mb), Some(2_000), "the full need did not fail: {}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

/// Stopped at its ceiling, a build doubles its per-job need; the turn that succeeds MEASURES it, and that guess ends.
/// 2026-12-23: kept forever, it held the coquille on one job. Sabotage: `floor` = the stored need.
#[test]
fn a_build_stopped_at_its_ceiling_keeps_the_measure_of_the_turn_that_succeeded() {
    let (d, lock) = runner_project("settled", "ceiling-exit 12");
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 300, whole_mb: 300, inside_mb: 0 });
    let mark = d.join("hit");
    std::fs::write(d.join("hit.report"), "process-peak-mb 150\nrebuilt-units 3\n").unwrap();
    let o = forge(&d, &["eater"], &[(ROLE, &format!("once:{}", mark.display()))]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("OVER ITS MEMORY CEILING"), "{}", said(&o));
    let n = forge_os::read_need(project(&lock)).unwrap();
    assert_eq!(n.per_job_mb, 150, "the measure, never the guess: {n:?}");
    assert!(n.whole_mb >= 1_200, "the whole keeps its headroom: {n:?}");
    assert_eq!(forge_os::read_measured_job(project(&lock)), Some(150));
    // A smaller build afterwards never goes under it.
    let o = forge(&d, &["eater"], &[(ROLE, "report:process-peak-mb 20;rebuilt-units 1")]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert_eq!(forge_os::read_need(project(&lock)).unwrap().per_job_mb, 150, "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

/// What a build wrote to the runner's RAM disk is kept for the next one, and forgotten when a build is stopped at its
/// ceiling: the turn after counts the whole disk again. Sabotage: the forgetting removed (`Some(31)` still read).
#[test]
fn a_build_keeps_what_it_wrote_to_the_ram_disk_until_one_is_stopped_at_its_ceiling() {
    let (d, lock) = runner_project("wrote", "ceiling-exit 12");
    let o = forge(&d, &["eater"], &[(ROLE, "report:process-peak-mb 40;ram-disk-mb 31;ram-disk-free-mb 900;rebuilt-units 2")]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert_eq!(forge_os::read_disk_wrote(project(&lock)), Some(31), "{}", said(&o));
    let mark = d.join("hit");
    let o = forge(&d, &["eater"], &[(ROLE, &format!("once:{}", mark.display()))]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("OVER ITS MEMORY CEILING"), "{}", said(&o));
    assert_eq!(forge_os::read_disk_wrote(project(&lock)), None, "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}

/// A source younger than the binary blocks `--install` until a WHOLE release build has seen it, even one that had
/// nothing to rebuild (2026-12-23: a test file edited after the build, the install refused forever). Sabotage: the
/// stamp never written, or written by a build of one package.
#[test]
fn an_install_trusts_a_whole_release_build_that_had_nothing_to_rebuild() {
    let (d, lock) = (scratch("vouch"), lock_name("vouch"));
    let me = std::env::current_exe().unwrap();
    conf(&d, &d.join("t"), &lock, &format!("runner {} --exact --quiet eater --", me.display()));
    let (built, dest) = (d.join("t").join("release"), d.join("out"));
    std::fs::create_dir_all(&built).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(built.join(format!("tool{}", std::env::consts::EXE_SUFFIX)), "new").unwrap();
    std::fs::write(d.join("lib.rs"), "// a test file edited after the build\n").unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    std::fs::File::options().write(true).open(d.join("lib.rs")).unwrap().set_modified(later).unwrap();
    let install = || forge(&d, &["--install", "tool", dest.to_str().unwrap()], &[]);
    for (args, code) in [(vec!["build", "--release", "-p", "x"], 4), (vec!["build", "--release"], 0)] {
        let b = forge(&d, &args, &[(ROLE, NOTHING)]);
        assert_eq!(b.status.code(), Some(0), "{args:?}: {}", said(&b));
        let o = install();
        assert_eq!(o.status.code(), Some(code), "after {args:?}: {}", said(&o));
    }
    std::fs::File::options().write(true).open(d.join("lib.rs")).unwrap().set_modified(later + Duration::from_secs(1)).unwrap();
    assert_eq!(install().status.code(), Some(4), "written after cargo looked: refused again");
    let _ = std::fs::remove_dir_all(&d);
}

/// Two builds of ONE project started together: the second says it waits, then starts when the first ends.
#[test]
fn a_second_build_of_a_project_starts_when_the_first_ends() {
    let (d, _lock) = runner_project("twice", "");
    let mark = d.join("held");
    let first = bare(&d).args(["eater"]).env(ROLE, format!("held:{}", mark.display())).stderr(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !mark.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(mark.exists(), "the first build never started");
    let second = bare(&d).args(["eater"]).env(ROLE, NOTHING).env("ADMIT_WAIT_REPORT", d.join("waits")).stderr(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
    // Its wait is DECLARED to the caller (a bench takes it off its limit): the report is the proof it waits.
    while !std::fs::read_to_string(d.join("waits")).is_ok_and(|t| t.contains("wait ")) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::fs::write(d.join("held.end"), "").unwrap();
    let released = Instant::now();
    let o = second.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("another build of this project"), "{}", said(&o));
    assert!(released.elapsed() < Duration::from_secs(10), "{:?}", released.elapsed());
    let _ = { first }.wait();
    let _ = std::fs::remove_dir_all(&d);
}

/// A build that waits at the memory door runs nothing: a build never measured, which starts only when nothing runs, starts
/// at once beside it, and measures itself as a lone one (F17). Paid 2026-12-19: 45 min behind a build that never started.
#[test]
fn an_unmeasured_build_never_waits_for_one_that_waits_at_the_door() {
    let d = scratch("behind");
    let lock = lock_name("behind");
    conf(&d, &d.join("target"), &lock, "");
    let mut waiting = forge_os::take_place(&lock, 5_000, 0, 4).unwrap().expect("the test takes a place first");
    waiting.waits(&lock);
    let o = forge(&d, &["--version"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(!said(&o).contains("waiting for room"), "{}", said(&o));
    assert!(forge_os::read_need(project(&lock)).is_some(), "measured as a build that ran alone");
    drop(waiting);
    let _ = std::fs::remove_dir_all(&d);
}

/// A build near its ceiling while memory is free is given more WHILE it compiles: it ends at its first turn. Its need was
/// measured on a small change (ceiling 600 MB); it holds 500, then waits for the kernel to give it 300 more. Windows: a
/// refused commit is an answer there, a killed process on Linux (admit's door case 14 proves the raise on both).
#[cfg(windows)]
#[test]
fn a_build_near_its_ceiling_is_given_more_while_it_compiles() {
    let (d, lock) = runner_project("raise", "");
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 300, whole_mb: 300, inside_mb: 0 });
    let o = forge(&d, &["eater"], &[(ROLE, "press:500:300")]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("memory ceiling raised to 900 MB") && !said(&o).contains("OVER ITS MEMORY CEILING"), "{}", said(&o));
    let _ = std::fs::remove_dir_all(&d);
}
