//! `stack fleet` seen RED on a real repository: a Rust repository without its stack must turn the fleet red
//! (the pure verdict is tested in stack-plan; this proves the walk over real folders and git on every OS).

use std::path::{Path, PathBuf};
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

fn git(dir: &Path, args: &[&str]) {
    let ok = free("git").args(args).current_dir(dir).output().unwrap().status.success();
    assert!(ok, "git {args:?} failed in {}", dir.display());
}

/// The PATH of this test with ONE program missing and its neighbours kept: a system that installs every program in one
/// folder (Arch: `/usr/bin`) would lose git with the judge if the folder itself were dropped.
fn path_without(program: &Path, top: &Path) -> Vec<PathBuf> {
    let held = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect::<Vec<_>>();
    held.into_iter().enumerate().filter_map(|(i, d)| if d.join(program).is_file() { neighbours(&d, program, &top.join(format!("rest-{i}"))) } else { Some(d) }).collect()
}

#[cfg(unix)]
fn neighbours(dir: &Path, program: &Path, rest: &Path) -> Option<PathBuf> {
    std::fs::create_dir_all(rest).unwrap();
    for e in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_name() != program.as_os_str()) {
        std::os::unix::fs::symlink(e.path(), rest.join(e.file_name())).unwrap();
    }
    Some(rest.to_path_buf())
}

/// Windows gives each program its own folder, and a link there asks for a right: the folder goes.
#[cfg(not(unix))]
fn neighbours(_: &Path, _: &Path, _: &Path) -> Option<PathBuf> {
    None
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

/// The bench keeps its mutants in a linked copy beside the project: its reds are the project's, at another moment.
#[test]
fn a_linked_copy_is_judged_only_where_its_repository_is_not() {
    let top = scratch("linked");
    let (fleet, away) = (top.join("fleet"), top.join("away"));
    let repo = fleet.join("whole");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&away).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"whole\"\nversion = \"0.1.0\"\n").unwrap();
    git(&repo, &["add", "Cargo.toml"]);
    git(&repo, &["-c", "user.name=x", "-c", "user.email=x@example.com", "commit", "-q", "-m", "one"]);
    for copy in [fleet.join("beside"), away.join("alone")] {
        git(&repo, &["worktree", "add", "-q", "--detach", copy.to_str().unwrap()]);
    }
    let run = |dir: &Path| String::from_utf8_lossy(&free(env!("CARGO_BIN_EXE_stack")).arg("fleet").arg(dir).current_dir(&top).output().unwrap().stderr).into_owned();
    let (met, unmet) = (run(&fleet), run(&away));
    let _ = std::fs::remove_dir_all(&top);
    assert!(met.contains("RED: whole") && !met.contains("beside"), "{met}");
    assert!(unmet.contains("RED: alone"), "{unmet}");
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

/// F34 on a real repository: a page on the disk that git does not track is seen by nobody, so it is still missing.
#[test]
fn a_public_repository_without_its_security_page_is_red_until_it_is_tracked() {
    let repo = scratch("papers");
    git(&repo, &["init", "-q"]);
    for (f, text) in [("stack.conf", "visibility public\n"), ("README.md", "x\n"), ("LICENSE", "x\n"), ("SECURITY.md", "x\n")] {
        std::fs::write(repo.join(f), text).unwrap();
    }
    git(&repo, &["add", "stack.conf", "README.md", "LICENSE"]);
    let check = || {
        let o = free(env!("CARGO_BIN_EXE_stack")).arg("check").current_dir(&repo).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
    };
    let untracked = check();
    git(&repo, &["add", "SECURITY.md"]);
    let tracked = check();
    let _ = std::fs::remove_dir_all(&repo);
    assert!(untracked.contains("MISSING: a public project shows SECURITY.md") && !untracked.contains("shows LICENSE"), "{untracked}");
    assert!(!tracked.contains("a public project shows"), "{tracked}");
}

/// F33 through the real binary: each tracked lock is asked in its own folder, the red is kept in the file, and the fleet
/// says it; no judge on PATH, or one that names no flaw and is not green, is a red too, never a green.
#[test]
fn a_flaw_is_red_kept_for_the_fleet_and_a_missing_judge_too() {
    let top = scratch("flaws");
    let repo = top.join("projects").join("shop");
    std::fs::create_dir_all(repo.join("tool")).unwrap();
    git(&repo, &["init", "-q"]);
    for f in ["Cargo.toml", "Cargo.lock", "tool/Cargo.lock"] {
        std::fs::write(repo.join(f), "version = 4\n").unwrap();
    }
    git(&repo, &["add", "."]);
    // The stand-in is `stack` itself under the judge's name (its usage, then 1): a script has no such name on every system.
    let bin = top.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let judge = bin.join(format!("cargo-deny{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_stack"), &judge).unwrap();
    let mine = path_without(Path::new(judge.file_name().unwrap()), &top);
    let run = |with: bool, args: &[&str]| {
        let mut dirs = mine.clone();
        if with {
            dirs.insert(0, bin.clone());
        }
        let o = free(env!("CARGO_BIN_EXE_stack")).args(args).current_dir(&top).env("PATH", std::env::join_paths(dirs).unwrap()).output().unwrap();
        (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let (kept, projects) = (top.join("state").join("look.txt"), top.join("projects"));
    let (kept, projects) = (kept.to_str().unwrap(), projects.to_str().unwrap());
    let absent = run(false, &["flaws", "--into", kept, projects]);
    let kept_text = std::fs::read_to_string(kept).unwrap();
    let deaf = run(true, &["flaws", projects]);
    std::fs::write(kept, format!("looked {}\n", u64::MAX)).unwrap();
    let clean = run(false, &["fleet", "--flaws", kept, projects]);
    std::fs::write(kept, format!("looked {}\nshop: RUSTSEC-1: broken\n", u64::MAX)).unwrap();
    let red = run(false, &["fleet", "--flaws", kept, projects]);
    let _ = std::fs::remove_dir_all(&top);
    assert_eq!(absent.0, Some(1), "{}", absent.1);
    assert!(kept_text.starts_with("looked ") && kept_text.contains("\nshop: known flaws not judged (cargo-deny not on PATH"), "{kept_text}");
    assert!(kept_text.contains("\nshop: tool: known flaws not judged"), "every tracked lock is asked: {kept_text}");
    assert_eq!(deaf.0, Some(1), "{}", deaf.1);
    assert!(deaf.1.contains("KNOWN FLAW: shop: known flaws not judged (stack: usage:"), "its own words are said: {}", deaf.1);
    assert!(!clean.1.contains("RUSTSEC") && !clean.1.contains("known flaws"), "{}", clean.1);
    assert!(red.1.contains("RED: shop: RUSTSEC-1: broken"), "{}", red.1);
}

/// F35 through the real binary: only the repository no remote holds is copied, a later and a rewritten commit follow, the
/// copy clones back whole, and a place that cannot be written is a red kept for the fleet.
#[test]
fn commits_that_exist_here_only_get_a_second_copy_kept_up_to_date() {
    let top = scratch("copies");
    let (projects, place, kept) = (top.join("projects"), top.join("place"), top.join("look.txt"));
    let (shop, pushed) = (projects.join("shop"), projects.join("pushed"));
    let commit = |repo: &Path, words: &[&str]| {
        git(repo, &[&["-c", "user.name=x", "-c", "user.email=x@example.com", "commit", "-q", "--allow-empty"], words].concat());
    };
    for r in [&shop, &pushed] {
        std::fs::create_dir_all(r).unwrap();
        git(r, &["init", "-q", "-b", "main"]);
        commit(r, &["-m", "one"]);
    }
    commit(&shop, &["-m", "two"]);
    // Cloned with a part of its history: git refuses its branches to a copy that did not ask for them so, and says success.
    let partial = projects.join("partial");
    git(&top, &["clone", "-q", "--no-local", "--depth", "1", shop.to_str().unwrap(), partial.to_str().unwrap()]);
    commit(&partial, &["-m", "mine"]);
    git(&pushed, &["update-ref", "refs/remotes/origin/main", "main"]);
    let run = |to: &Path| {
        let o = free(env!("CARGO_BIN_EXE_stack")).arg("copies").arg("--into").arg(&kept).arg(to).arg(&projects).current_dir(&top).output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let head = |dir: &Path| {
        let o = free("git").arg("-C").arg(dir).args(["rev-parse", "main"]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let copy = place.join("shop.git");
    let first = run(&place);
    let same = head(&copy) == head(&shop);
    commit(&shop, &["--amend", "-m", "rewritten"]);
    let second = run(&place);
    let part = head(&place.join("partial.git")) == head(&partial);
    let followed = head(&copy) == head(&shop);
    let back = top.join("back");
    git(&top, &["clone", "-q", copy.to_str().unwrap(), back.to_str().unwrap()]);
    let whole = head(&back) == head(&shop);
    let only = !place.join("pushed.git").exists();
    let kept_first = std::fs::read_to_string(&kept).unwrap();
    let relative = run(Path::new("somewhere"));
    let file = top.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let refused = run(&file);
    let red = std::fs::read_to_string(&kept).unwrap();
    let _ = std::fs::remove_dir_all(&top);
    // The test's place is on its projects' own disk: copied, and said to protect nothing.
    for r in [&first, &second] {
        assert!(r.0 == Some(1) && r.1.contains("shop: copied, but on the same disk"), "{}", r.1);
    }
    assert!(relative.0 == Some(1) && relative.1.contains("REFUSED: the place of the copies is no absolute path here"), "{}", relative.1);
    assert!(same && followed && whole && only && part, "{same} {followed} {whole} {only} {part} {}", first.1);
    assert_eq!(kept_first.lines().count(), 3, "{kept_first}");
    assert_eq!(refused.0, Some(1), "{}", refused.1);
    assert!(red.contains("\nshop: its commits exist on this disk only, not copied"), "{red}");
}
