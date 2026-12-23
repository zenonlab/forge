//! The REAL cargo, on a crate of one line, under a cargo config that names the door: refused outside forge, built by
//! forge. Its own cargo home: this machine's config never decides the test.
mod common;
use common::*;
use std::path::Path;
use std::process::{Command, Output};

fn crate_under_the_door(d: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src").join("lib.rs"), "pub fn one() -> u8 { 1 }\n").unwrap();
    std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n").unwrap();
    let home = d.join("cargo-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), forge_decide::with_door("", env!("CARGO_BIN_EXE_cargo-through-forge")).unwrap()).unwrap();
    home
}

fn cargo(d: &Path, home: &Path, args: &[&str]) -> Output {
    let mut c = Command::new("cargo");
    c.current_dir(d).args(args).env("CARGO_HOME", home).env("CARGO_TARGET_DIR", d.join("target"));
    c.env_remove(forge_decide::WRAPPER_VAR).output().unwrap()
}

#[test]
fn a_cargo_outside_forge_is_refused_and_the_same_build_by_forge_passes() {
    let d = scratch("cargo-door");
    let lock = lock_name("cargo-door");
    conf(&d, &d.join("target"), &lock, "");
    let home = crate_under_the_door(&d);
    let outside = cargo(&d, &home, &["build"]);
    assert!(!outside.status.success(), "a cargo outside forge built");
    assert!(said(&outside).contains(forge_decide::DOOR_REFUSAL), "{}", said(&outside));
    let question = cargo(&d, &home, &["metadata", "--format-version", "1", "--no-deps"]);
    assert!(question.status.success(), "a question is answered: {}", said(&question));
    let inside = bare(&d).args(["build"]).env("CARGO_HOME", &home).env_remove(forge_decide::WRAPPER_VAR).output().unwrap();
    assert_eq!(inside.status.code(), Some(0), "{}", said(&inside));
}

/// Installing the door writes it into the cargo config; `--status` says whether a cargo outside forge is refused.
#[test]
fn installing_the_door_sets_it_and_the_status_says_it() {
    let d = scratch("door-install");
    let lock = lock_name("door-install");
    let target = d.join("target");
    conf(&d, &target, &lock, "");
    let home = d.join("cargo-home");
    let bin = d.join("bin");
    for f in [&home, &bin, &target.join("release")] {
        std::fs::create_dir_all(f).unwrap();
    }
    std::fs::write(target.join("release").join(format!("{}{}", forge_decide::DOOR, std::env::consts::EXE_SUFFIX)), "door").unwrap();
    let run = |args: &[&str]| bare(&d).args(args).env("CARGO_HOME", &home).output().unwrap();
    let before = run(&["--status"]);
    assert!(String::from_utf8_lossy(&before.stdout).contains("cargo outside forge: NOT refused"), "{before:?}");
    let o = run(&["--install", forge_decide::DOOR, bin.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(forge_decide::door_set(&std::fs::read_to_string(home.join("config.toml")).unwrap()));
    let after = run(&["--status"]);
    assert!(String::from_utf8_lossy(&after.stdout).contains("cargo outside forge: refused"), "{after:?}");
}

/// A cargo config that is there and cannot be read (here a folder) is never replaced, and the install says it.
#[test]
fn an_unreadable_cargo_config_is_left_alone_and_the_install_is_refused() {
    let d = scratch("door-unreadable");
    let lock = lock_name("door-unreadable");
    let target = d.join("target");
    conf(&d, &target, &lock, "");
    let config = d.join("cargo-home").join("config.toml");
    let bin = d.join("bin");
    for f in [&config, &bin, &target.join("release")] {
        std::fs::create_dir_all(f).unwrap();
    }
    std::fs::write(target.join("release").join(format!("{}{}", forge_decide::DOOR, std::env::consts::EXE_SUFFIX)), "door").unwrap();
    let o = bare(&d).args(["--install", forge_decide::DOOR, bin.to_str().unwrap()]).env("CARGO_HOME", d.join("cargo-home")).output().unwrap();
    assert_ne!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("the door is not set"), "{}", said(&o));
    assert!(config.is_dir());
}
