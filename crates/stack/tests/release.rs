//! `stack release` on real repositories, a real public main and the real cargo: a project pinned to an older commit is
//! moved to the published one and committed, and the release then stops at the first proof it cannot obtain.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A program started free of the caller's repository: the bench plays these tests with its own `GIT_INDEX_FILE`.
fn free(program: &str) -> Command {
    let names = Command::new("git").args(["rev-parse", "--local-env-vars"]).output().unwrap().stdout;
    let mut c = Command::new(program);
    for v in String::from_utf8(names).unwrap().lines() {
        c.env_remove(v);
    }
    c
}

/// The address the projects pin: git reads it from the local public repository (`insteadOf`), never from a network. Not a
/// `file://` address: the git of Windows refuses one that names a drive.
const URL: &str = "https://door.invalid/door.git";

/// `free`, on a machine where `URL` is the public repository of `top` and cargo keeps nothing outside `top`.
fn machine(program: &str, top: &Path) -> Command {
    let mut c = free(program);
    c.env("GIT_CONFIG_GLOBAL", top.join("gitconfig")).env("CARGO_HOME", top.join("cargo")).env("CARGO_NET_GIT_FETCH_WITH_CLI", "true");
    c
}

fn run(program: &str, dir: &Path, args: &[&str]) -> String {
    let top = dir.ancestors().find(|d| d.join("gitconfig").is_file()).unwrap();
    let o = machine(program, top).args(args).current_dir(dir).output().unwrap();
    assert!(o.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

fn repository(dir: &Path, manifest: &str) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    run("git", dir, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "t"), ("user.email", "t@example.org"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
        run("git", dir, &["config", k, v]);
    }
}

fn commit(dir: &Path, title: &str) -> String {
    run("git", dir, &["add", "-A"]);
    run("git", dir, &["commit", "-q", "-m", title]);
    run("git", dir, &["rev-parse", "HEAD"])
}

/// `door` published twice, `user` built on its first commit, `other` that pins nothing. Returns the published commit.
fn fleet(name: &str) -> (PathBuf, String) {
    let top = std::env::temp_dir().join(format!("stack-release-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    let work = top.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(top.join("gitconfig"), format!("[url \"{}\"]\n\tinsteadOf = {URL}\n", top.join("public.git").to_string_lossy().replace('\\', "/"))).unwrap();
    let door = work.join("door");
    repository(&door, "[package]\nname = \"door\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    run("git", &top, &["init", "-q", "--bare", "-b", "main", "public.git"]);
    let old = commit(&door, "First door");
    std::fs::write(door.join("src/lib.rs"), "pub fn open() {}\n").unwrap();
    let new = commit(&door, "Second door");
    run("git", &door, &["push", "-q", URL, "main"]);
    run("git", &door, &["config", "stack.publishUrl", URL]);
    let user = work.join("user");
    repository(&user, &format!("[package]\nname = \"user\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\ndoor = {{ git = \"{URL}\", rev = \"{old}\" }}\n"));
    run("cargo", &user, &["generate-lockfile", "-q"]);
    commit(&user, "Use the door");
    let other = work.join("other");
    repository(&other, "[package]\nname = \"other\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    commit(&other, "Alone");
    (top, new)
}

fn release(top: &Path, args: &[&str]) -> Output {
    let work = top.join("work");
    machine(env!("CARGO_BIN_EXE_stack"), top).arg("release").args(args).arg(&work).current_dir(work.join("door")).output().unwrap()
}

#[test]
fn a_release_names_the_projects_it_moves_and_touches_nothing_when_asked_the_plan() {
    let (top, _) = fleet("plan");
    let user = top.join("work/user");
    let before = run("git", &user, &["rev-parse", "HEAD"]);
    let o = release(&top, &["none.txt", "--plan"]);
    let after = (run("git", &user, &["rev-parse", "HEAD"]), run("git", &user, &["status", "--porcelain"]));
    let _ = std::fs::remove_dir_all(&top);
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().collect::<Vec<_>>(), ["door: Install", "user: Move"], "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(after, (before, String::new()));
}

#[test]
fn a_release_moves_and_commits_a_user_then_stops_at_the_proof_it_cannot_have() {
    let (top, new) = fleet("move");
    let user = top.join("work/user");
    let o = release(&top, &["none.txt"]);
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    let lock = std::fs::read_to_string(user.join("Cargo.lock")).unwrap();
    let title = run("git", &user, &["log", "-1", "--format=%s"]);
    let left = run("git", &user, &["status", "--porcelain"]);
    let _ = std::fs::remove_dir_all(&top);
    assert!(lock.contains(&format!("#{new}")), "{said}");
    assert_eq!(title, format!("Build on the published door {}", &new[..12]));
    assert_eq!(left, "", "the pin and its lock are committed together");
    // `user` has no bench: nothing proves it, so it is neither released nor silently let through.
    assert_eq!(o.status.code(), Some(1), "{said}");
    assert!(said.contains("door: released") && said.contains("Prove was played") && !said.contains("user: released"), "{said}");
}

#[test]
fn a_release_never_touches_a_project_with_uncommitted_work() {
    let (top, _) = fleet("dirty");
    let user = top.join("work/user");
    std::fs::write(user.join("src/lib.rs"), "// mine\n").unwrap();
    let before = run("git", &user, &["rev-parse", "HEAD"]);
    let o = release(&top, &["none.txt"]);
    let after = (run("git", &user, &["rev-parse", "HEAD"]), std::fs::read_to_string(user.join("src/lib.rs")).unwrap());
    let _ = std::fs::remove_dir_all(&top);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("user holds uncommitted changes"));
    assert_eq!(after, (before, "// mine\n".to_string()));
}

#[test]
fn a_second_release_of_a_project_is_refused_while_the_first_is_at_work() {
    let (top, new) = fleet("twice");
    let user = top.join("work/user");
    let first = std::fs::File::create(user.join(".git/stack-release.lock")).unwrap();
    first.lock().unwrap();
    let refused = release(&top, &["none.txt"]);
    let untouched = std::fs::read_to_string(user.join("Cargo.lock")).unwrap();
    drop(first);
    let after = release(&top, &["none.txt"]);
    let moved = std::fs::read_to_string(user.join("Cargo.lock")).unwrap();
    let _ = std::fs::remove_dir_all(&top);
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert_eq!(refused.status.code(), Some(1), "{said}");
    assert!(said.contains("another `stack release` is at work on user"), "{said}");
    assert!(!untouched.contains(&format!("#{new}")), "the first one's project is left alone");
    assert!(moved.contains(&format!("#{new}")), "{}", String::from_utf8_lossy(&after.stderr));
}

/// Every question to `gh` carries the publication's own token: one that leaned on a login of the machine refused to
/// publish from a new computer that held the right token (2027-01-01).
#[test]
fn the_public_ci_is_read_with_the_publications_own_token() {
    let sources = [include_str!("../src/main.rs"), include_str!("../src/release.rs")];
    let asked: Vec<&str> = sources.iter().flat_map(|s| s.lines()).filter(|l| l.contains("command(\"gh\")")).collect();
    assert_eq!(asked.len(), 1, "gh is called from one place only: {asked:?}");
    assert!(asked[0].contains(".env(\"GH_TOKEN\", token)"), "{}", asked[0]);
}
