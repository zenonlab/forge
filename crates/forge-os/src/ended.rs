//! How a program forge ran ended: its exit code, or 128 + the signal that killed it, said by name.
//! 🛑 NEVER `code().unwrap_or(1)`: under Unix a program ended by a signal has no code, and 1 without a word reads like an
//! ordinary failure (2026-12-22: a segmentation fault on a GitHub runner, nothing to read). The decision is admit's.

use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

/// The code of the program `name`, a signal said on stderr first; an end nobody could read = 1.
pub fn ended(name: &str, status: std::io::Result<ExitStatus>) -> i32 {
    let Ok(status) = status else { return 1 };
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(not(unix))]
    let signal = None;
    let (code, said) = admit::decide::ended(name, status.code(), signal);
    if let Some(said) = said {
        eprintln!("{said}");
    }
    code
}

/// Runs one command to its end in `dir` (stdio inherited), its exit code or why it could not start.
pub fn run(words: &[String], dir: &Path) -> Result<i32, String> {
    let (program, args) = words.split_first().ok_or("empty command")?;
    let status = Command::new(program).args(args).current_dir(dir).stdin(Stdio::null()).status();
    status.map(|s| ended(program, Ok(s))).map_err(|e| format!("cannot start {program} ({e})"))
}

/// What a command printed, when it ended well; `None` = it did not run, or failed.
pub fn said(words: &[String]) -> Option<String> {
    let (program, args) = words.split_first()?;
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_failed_said_nothing() {
        let shell = |line: &str| if cfg!(windows) { ["cmd", "/d", "/c", line] } else { ["env", "sh", "-c", line] }.map(String::from);
        assert_eq!(said(&shell("echo 729 x")).unwrap().trim_end(), "729 x");
        assert_eq!(said(&shell("echo 729 x&& exit 3")), None);
        assert_eq!(said(&["no-such-program-of-forge".into()]), None);
    }

    fn played(line: &str) -> Result<i32, String> {
        let shell = if cfg!(windows) { ["cmd", "/d", "/c", line] } else { ["env", "sh", "-c", line] };
        run(&shell.map(String::from), Path::new("."))
    }

    #[test]
    fn a_command_answers_its_code_and_a_signal_never_answers_one() {
        assert_eq!(played("exit 7"), Ok(7));
        assert_eq!(played("exit 0"), Ok(0));
        #[cfg(unix)]
        assert_eq!(played("kill -9 $$"), Ok(137));
        assert!(run(&["no-such-program-here".to_string()], Path::new(".")).unwrap_err().starts_with("cannot start no-such-program-here"));
        assert_eq!(ended("cargo", Err(std::io::Error::other("unreadable"))), 1);
    }

    #[test]
    fn no_source_of_forge_reads_an_end_by_hand() {
        for (file, src) in [("lib.rs", include_str!("lib.rs")), ("needs.rs", include_str!("needs.rs")), ("places.rs", include_str!("places.rs")), ("trees.rs", include_str!("trees.rs")), ("unix.rs", include_str!("unix.rs")), ("win.rs", include_str!("win.rs")), ("main.rs", include_str!("../../forge/src/main.rs")), ("arbiter.rs", include_str!("../../forge/src/arbiter.rs")), ("evict.rs", include_str!("../../forge/src/evict.rs")), ("install.rs", include_str!("../../forge/src/install.rs")), ("project.rs", include_str!("../../forge/src/project.rs"))] {
            assert!(!src.contains(".code().unwrap_or("), "{file}: an end read by hand hides a signal: go through forge_os::ended");
        }
    }
}
