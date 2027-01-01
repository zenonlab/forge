//! The REAL cargo beside a job that holds every core but one: one crate at a time, then two once that job ends.
mod common;
use common::*;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Waits for what the build writes (bounded: a test never hangs).
fn until(what: &str, so: impl Fn() -> bool) {
    for _ in 0..1500 {
        if so() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("never happened: {what}");
}

/// Two crates that need nothing of each other; each one's build script says it started, then waits for `open`.
fn two_crates(d: &Path) {
    std::fs::write(d.join("Cargo.toml"), "[workspace]\nmembers = [\"a\", \"b\"]\nresolver = \"3\"\n").unwrap();
    let script = "fn main() {\n    let d = std::path::PathBuf::from(std::env::var(\"LEND_DIR\").unwrap());\n    std::fs::write(d.join(format!(\"started-{}\", std::env::var(\"CARGO_PKG_NAME\").unwrap())), \"\").unwrap();\n    for _ in 0..1500 {\n        if d.join(\"open\").exists() {\n            return;\n        }\n        std::thread::sleep(std::time::Duration::from_millis(20));\n    }\n    std::process::exit(9);\n}\n";
    for c in ["a", "b"] {
        std::fs::create_dir_all(d.join(c).join("src")).unwrap();
        std::fs::write(d.join(c).join("Cargo.toml"), format!("[package]\nname = \"{c}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")).unwrap();
        std::fs::write(d.join(c).join("src").join("lib.rs"), "").unwrap();
        std::fs::write(d.join(c).join("build.rs"), script).unwrap();
    }
}

#[test]
fn eater() {
    play_role();
}

#[test]
fn a_running_build_gets_the_cores_a_finished_job_leaves() {
    if forge_os::places() < 2 {
        return;
    }
    let d = scratch("lend");
    let lock = lock_name("lend");
    conf(&d, &d.join("target"), &lock, "");
    two_crates(&d);
    // Measured, as after its first build: an unmeasured one is lent nothing.
    forge_os::write_need(project(&lock), forge_decide::Need { per_job_mb: 300, whole_mb: 1_200, inside_mb: 0 });
    let mark = d.join("held");
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "eater", "--quiet"])
        .env(ROLE, format!("cores-but-one:{}", mark.display()))
        .env("ADMIT_LEDGER", d.join("admit-ledger"))
        .env("ADMIT_MACHINE_CONF", d.join("no-admit-file"))
        .env_remove("ADMIT_CORES")
        .spawn()
        .unwrap();
    until("the holder started", || mark.exists());
    // The machine's own cargo, which builds here; behind the wrapper it asks a forge whose machine file names this lock.
    std::fs::write(d.join("machine.conf"), format!("lock {}\n", &*lock)).unwrap();
    let machines = std::env::var_os("PATH").unwrap_or_default();
    let build = bare(&d).env("PATH", machines).env("FORGE_MACHINE_CONF", d.join("machine.conf")).arg("build").env("LEND_DIR", &*d).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let started = || ["a", "b"].iter().filter(|c| d.join(format!("started-{c}")).exists()).count();
    until("a first crate", || started() == 1);
    // DECLARED time: nothing signals « it did not happen ».
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(started(), 1, "two jobs on the one core left");
    std::fs::write(format!("{}.end", mark.display()), "").unwrap();
    assert_eq!(holder.wait().unwrap().code(), Some(0));
    until("the second crate, the first one still running", || started() == 2);
    std::fs::write(d.join("open"), "").unwrap();
    let o = build.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("idle cores lent: up to"), "{}", said(&o));
}
