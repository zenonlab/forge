//! How a build's tree ends on Unix, on the REAL binary. Alone in its file: the CI plays it again as root on Ubuntu, a
//! machine thrown away afterwards, where the fault of 2026-12-23 ends every process and is therefore red.
#![cfg(unix)]

mod common;
use common::*;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::Duration;

/// A GREEN build that leaves a program behind: forge ends it, and never through the `kill` program, whose reading of
/// `-<group>` changes with the system (Ubuntu 24.04: `-1398999` is -1, every process of the machine; paid on
/// 2026-12-23, a server ended twice). A `kill` of our own stands first on PATH and says whether it was called.
/// Sabotage: `stop_tree` back on `Command::new("kill")`: called, and what was left behind lives on.
#[test]
fn a_green_build_ends_what_it_left_behind_without_the_kill_program() {
    let d = scratch("green-tree");
    let called = d.join("kill-called");
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("kill"), format!("#!/bin/sh\necho \"$@\" >> '{}'\n", called.display())).unwrap();
    std::fs::set_permissions(bin.join("kill"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let build = d.join("build.sh");
    std::fs::write(&build, "(sleep 60; echo late) &\necho built\n").unwrap();
    conf(&d, &d.join("target"), &lock_name("green-tree"), "runner sh");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut f = bare(&d).arg(&build).env("PATH", path).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    // The program left behind holds forge's stdout: the end of the read proves it is gone, the kernel says when.
    let mut out = f.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = out.read_to_string(&mut text);
        let _ = tx.send(text);
    });
    assert_eq!(f.wait().unwrap().code(), Some(0), "the build itself is green");
    // A BOUND, not a wait: the program left behind would live 60 s.
    let text = rx.recv_timeout(Duration::from_secs(10)).expect("a program the build left behind still runs");
    assert_eq!(text, "built\n");
    assert!(!called.exists(), "the `kill` program was called: {}", std::fs::read_to_string(&called).unwrap_or_default());
    let _ = std::fs::remove_dir_all(&d);
}
