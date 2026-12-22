//! `stack fleet` seen RED on a real repository: a Rust repository without its stack must turn the fleet red
//! (the pure verdict is tested in stack-plan; this proves the walk over real folders and git on every OS).

use std::path::PathBuf;
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("stack-fleet-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A program started free of the caller's repository: the bench plays these tests with its own `GIT_INDEX_FILE`.
fn free(program: &str) -> Command {
    let names = Command::new("git").args(["rev-parse", "--local-env-vars"]).output().unwrap().stdout;
    let mut c = Command::new(program);
    for v in String::from_utf8(names).unwrap().lines() {
        c.env_remove(v);
    }
    c
}

fn git(dir: &PathBuf, args: &[&str]) {
    let ok = free("git").args(args).current_dir(dir).output().unwrap().status.success();
    assert!(ok, "git {args:?} failed in {}", dir.display());
}

#[test]
fn a_rust_repository_without_its_stack_turns_the_fleet_red() {
    let fleet = scratch("red");
    let repo = fleet.join("bare-rust");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"bare\"\nversion = \"0.1.0\"\n").unwrap();
    git(&repo, &["add", "Cargo.toml"]);
    let o = Command::new(env!("CARGO_BIN_EXE_stack")).arg("fleet").arg(&fleet).output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let _ = std::fs::remove_dir_all(&fleet);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("RED: bare-rust") && out.contains("stack.conf"), "the red names the repository and what it lacks: {out}");
}

#[test]
fn a_folder_with_no_rust_repository_is_red_never_a_silent_green() {
    let fleet = scratch("empty");
    let o = Command::new(env!("CARGO_BIN_EXE_stack")).arg("fleet").arg(&fleet).output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let _ = std::fs::remove_dir_all(&fleet);
    assert_eq!(o.status.code(), Some(1), "{out}");
}

/// F22 on a real repository: git's own record is read, whatever the disk of this system says of the file.
#[test]
fn a_hook_recorded_without_its_execute_bit_turns_the_check_red() {
    let repo = scratch("hook-bit");
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "core.hooksPath", ".githooks"]);
    std::fs::create_dir_all(repo.join(".githooks")).unwrap();
    std::fs::write(repo.join(".githooks/pre-commit"), "#!/bin/sh\n").unwrap();
    let check = || {
        let o = free(env!("CARGO_BIN_EXE_stack")).arg("check").current_dir(&repo).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
    };
    git(&repo, &["add", "--chmod=-x", ".githooks/pre-commit"]);
    let without = check();
    git(&repo, &["add", "--chmod=+x", ".githooks/pre-commit"]);
    let with = check();
    let _ = std::fs::remove_dir_all(&repo);
    assert!(without.contains("MISSING: .githooks/pre-commit is recorded without its execute bit"), "{without}");
    assert!(!with.contains("execute bit"), "{with}");
}

/// F22 beyond Rust: the fleet names the hook of a repository with no Cargo.toml, and of the repository the given
/// folder lives in (a home folder under git); once the bit is recorded, neither is named. The caller's
/// `GIT_INDEX_FILE` names an index that is neither one's: each repository still answers from its own.
#[test]
fn a_repository_without_rust_has_its_hooks_checked_by_the_fleet() {
    let home = scratch("any-hooks");
    let plain = home.join("projects").join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    for (repo, folder) in [(&home, "home-hooks"), (&plain, ".githooks")] {
        git(repo, &["init", "-q"]);
        git(repo, &["config", "core.hooksPath", folder]);
        std::fs::create_dir_all(repo.join(folder)).unwrap();
        std::fs::write(repo.join(folder).join("pre-commit"), "#!/bin/sh\n").unwrap();
    }
    let fleet = |bit: &str| {
        git(&home, &["add", bit, "home-hooks/pre-commit"]);
        git(&plain, &["add", bit, ".githooks/pre-commit"]);
        let o = Command::new(env!("CARGO_BIN_EXE_stack")).arg("fleet").arg(home.join("projects")).env("GIT_INDEX_FILE", home.join("another-index")).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
    };
    let (without, with) = (fleet("--chmod=-x"), fleet("--chmod=+x"));
    let _ = std::fs::remove_dir_all(&home);
    assert!(without.contains("RED: plain: .githooks/pre-commit is recorded without its execute bit"), "{without}");
    assert!(without.contains(": home-hooks/pre-commit is recorded without its execute bit"), "{without}");
    assert!(!with.contains("execute bit"), "{with}");
}
