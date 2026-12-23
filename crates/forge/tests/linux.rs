//! `forge --linux` on the REAL binary: the project's Linux build and install, through this machine's `linux` command
//! (here one that only says what it was asked: no Linux, no cargo is started).

mod common;
use common::*;

/// The name, the folder in memory and the command are forge's: a repository copies no conf and no script for it.
/// A binary older than its sources never goes in (2026-12-17, the same rule as an install on this side).
#[test]
fn a_linux_binary_is_installed_through_the_machines_linux_never_older_than_its_sources() {
    let d = scratch("linux");
    let lock = lock_name("linux");
    conf(&d, &d.join("target"), &lock, "");
    let whole = std::fs::read_to_string(d.join("forge.conf")).unwrap();
    let (own, machine): (Vec<&str>, Vec<&str>) = whole.lines().partition(|l| l.starts_with("name ") || l.starts_with("workdir "));
    std::fs::write(d.join("machine.conf"), machine.join("\n") + "\n").unwrap();
    std::fs::write(d.join("forge.conf"), own.join("\n") + "\n").unwrap();
    std::fs::write(d.join("lib.rs"), "// a source\n").unwrap();
    let machine = d.join("machine.conf");
    let env = [("FORGE_MACHINE_CONF", machine.to_str().unwrap()), ("FORGE_LINUX", if cfg!(windows) { "cmd /c echo" } else { "echo" })];
    let install = |folder: &str| forge(&d, &["--linux", "--install", "app", folder], &env);

    let stale = install("//opt/bin");
    assert_eq!(stale.status.code(), Some(4), "{}", said(&stale));
    assert!(said(&stale).contains("lib.rs"), "{}", said(&stale));

    let name = format!("{}-linux", project(&lock));
    forge_os::write_release_seen(&name, u128::from(forge_os::now_ms()) + 60_000);
    let done = install("//opt/bin");
    let _ = std::fs::remove_file(forge_os::need_file(&format!("{name}.release")));
    assert_eq!(done.status.code(), Some(0), "{}", said(&done));
    let ran = String::from_utf8_lossy(&done.stdout).into_owned();
    assert!(ran.contains(&format!("install -m 755 /dev/shm/{name}/release/app /opt/bin/app")), "{ran}");
    let _ = std::fs::remove_dir_all(&d);
}
