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

fn git(dir: &PathBuf, args: &[&str]) {
    let ok = Command::new("git").args(args).current_dir(dir).output().unwrap().status.success();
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
