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
