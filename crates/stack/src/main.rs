//! `stack`: puts and checks the fleet's mandatory stack in a Rust project (the repository holding the
//! current folder).
//!   stack install --public | --private [--build-own "<reason>"]   writes what is missing, never overwrites
//!   stack check                                                    0 = everything there and green, 1 = said
//!   stack hook pre-commit | stack hook commit-msg <file>           what the git hooks run
//! What a project carries: `forge.conf` (compiles through forge) or a declared own build; `stack.conf`
//! (visibility, gates, commit language); `.githooks/pre-commit` running `assay gates --only <gates>`;
//! `.githooks/commit-msg` refusing a non-English message where declared; `core.hooksPath`; hooks kept LF.
//! This file only assembles: every decision is in `stack-plan` (pure, tested).
#![forbid(unsafe_code)]

use stack_plan::{Build, StackConf};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn say(s: &str) {
    eprintln!("stack: {s}");
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).current_dir(root).stdin(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn repo_root() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    git(&cwd, &["rev-parse", "--show-toplevel"]).map(PathBuf::from).ok_or_else(|| format!("REFUSED: {} is not inside a git repository", cwd.display()))
}

/// Where cargo runs: the root if it holds a Cargo.toml, else the first sub-folder (by name) that does.
fn workdir(root: &Path) -> Option<String> {
    if root.join("Cargo.toml").is_file() {
        return Some(".".into());
    }
    let mut subs: Vec<String> = std::fs::read_dir(root).ok()?.flatten().filter(|e| e.path().join("Cargo.toml").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    subs.sort();
    subs.into_iter().next()
}

fn hooks_dir(root: &Path) -> Option<PathBuf> {
    git(root, &["config", "core.hooksPath"]).filter(|s| !s.is_empty()).map(|p| root.join(p))
}

/// `assay gates --only <g>` in `root`: Ok(findings count), Err = cannot measure.
fn measure_gate(root: &Path, gate: &str) -> Result<usize, String> {
    let o = Command::new("assay").args(["gates", "--only", gate]).current_dir(root).stdin(Stdio::null()).output().map_err(|e| format!("REFUSED: assay not on PATH ({e}): build it in the assay repository (forge build --release -p assay)"))?;
    let text = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    match o.status.code() {
        Some(0) => Ok(0),
        Some(1) => Ok(text.lines().filter(|l| !l.starts_with("assay gates:")).count().max(1)),
        _ => Err(format!("assay gates --only {gate} cannot measure: {}", text.trim())),
    }
}

fn write_new(path: &Path, text: &str, done: &mut Vec<String>) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{} ({e})", d.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{} ({e})", path.display()))?;
    #[cfg(unix)]
    if path.file_name().is_some_and(|n| n == "pre-commit" || n == "commit-msg") {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    }
    done.push(format!("wrote {}", path.display()));
    Ok(())
}

fn install(args: &[String]) -> Result<i32, String> {
    let public = match (args.iter().any(|a| a == "--public"), args.iter().any(|a| a == "--private")) {
        (true, false) => true,
        (false, true) => false,
        _ => return Err("REFUSED: say --public or --private (a public project carries every gate and English commits)".into()),
    };
    let build = match args.iter().position(|a| a == "--build-own") {
        Some(i) => Build::Own(args.get(i + 1).cloned().filter(|r| !r.trim().is_empty()).ok_or("REFUSED: --build-own needs its reason (which script, and when it moves to forge)")?),
        None => Build::Forge,
    };
    let root = repo_root()?;
    let name = stack_plan::project_name(&root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let mut done = Vec::new();
    if build == Build::Forge && !root.join("forge.conf").exists() {
        let w = workdir(&root).ok_or_else(|| format!("REFUSED: no Cargo.toml in {} nor in a sub-folder: not a Rust project", root.display()))?;
        write_new(&root.join("forge.conf"), &format!("# Read by forge (one compile door for every Rust project); where builds live is the machine's own file.\nname {name}\nworkdir {w}\n"), &mut done)?;
    }
    if !root.join("stack.conf").exists() {
        let (mut clean, mut dirty) = (Vec::new(), Vec::new());
        if !public {
            for g in stack_plan::GATES {
                match measure_gate(&root, g)? {
                    0 => clean.push(g),
                    n => dirty.push((g, n)),
                }
            }
        }
        write_new(&root.join("stack.conf"), &stack_plan::initial_conf(public, &clean, &dirty, &build), &mut done)?;
    }
    let hooks = match hooks_dir(&root) {
        Some(d) => d,
        None => {
            git(&root, &["config", "core.hooksPath", ".githooks"]).ok_or("REFUSED: git config core.hooksPath failed")?;
            done.push("git config core.hooksPath .githooks".into());
            root.join(".githooks")
        }
    };
    for hook in ["pre-commit", "commit-msg"] {
        let p = hooks.join(hook);
        let existing = std::fs::read_to_string(&p).ok();
        if let Some(t) = stack_plan::hook_with_line(existing.as_deref(), hook) {
            write_new(&p, &t, &mut done)?;
        }
    }
    let attr = root.join(".gitattributes");
    if let Some(t) = stack_plan::attributes_with(std::fs::read_to_string(&attr).ok().as_deref()) {
        write_new(&attr, &t, &mut done)?;
    }
    if done.is_empty() {
        say("nothing to install: everything was already there");
    }
    for d in &done {
        say(d);
    }
    check()
}

fn check() -> Result<i32, String> {
    let root = repo_root()?;
    let mut missing: Vec<String> = Vec::new();
    let conf: Option<StackConf> = match std::fs::read_to_string(root.join("stack.conf")) {
        Err(_) => {
            missing.push("stack.conf (run: stack install --public|--private)".into());
            None
        }
        Ok(t) => match stack_plan::parse(&t) {
            Ok(c) => Some(c),
            Err(e) => {
                missing.push(e);
                None
            }
        },
    };
    if let Some(c) = &conf {
        match &c.build {
            Build::Forge => match Command::new("forge").arg("--check").current_dir(&root).stdin(Stdio::null()).output() {
                Ok(o) if o.status.success() => {}
                Ok(o) => missing.push(format!("forge.conf: {}", String::from_utf8_lossy(&o.stderr).trim())),
                Err(e) => missing.push(format!("forge not on PATH ({e})")),
            },
            Build::Own(r) => say(&format!("builds through its own script (declared): {r}")),
        }
        if !c.gates.is_empty() {
            let o = Command::new("assay").args(["gates", "--only", &c.gates.join(",")]).current_dir(&root).stdin(Stdio::null()).output();
            match o {
                Ok(o) if o.status.success() => {}
                Ok(o) => missing.push(format!("gates {} are red:\n{}", c.gates.join(","), String::from_utf8_lossy(&o.stdout).trim_end())),
                Err(e) => missing.push(format!("assay not on PATH ({e})")),
            }
        }
        let out = stack_plan::left_out(c);
        if !out.is_empty() {
            say(&format!("gates NOT carried (declared): {} # {}", out.join(", "), c.gates_left_out_reason.as_deref().unwrap_or("")));
        }
    }
    match hooks_dir(&root) {
        None => missing.push("core.hooksPath unset (the hooks never run)".into()),
        Some(d) => {
            for hook in ["pre-commit", "commit-msg"] {
                let t = std::fs::read_to_string(d.join(hook)).ok();
                if stack_plan::hook_with_line(t.as_deref(), hook).is_some() {
                    missing.push(format!("{} lacks the stack line", d.join(hook).display()));
                }
            }
        }
    }
    if stack_plan::attributes_with(std::fs::read_to_string(root.join(".gitattributes")).ok().as_deref()).is_some() {
        missing.push(format!(".gitattributes lacks `{}`", stack_plan::ATTRIBUTES_LINE));
    }
    if missing.is_empty() {
        say(&format!("{}: the stack is complete and green", root.display()));
        return Ok(0);
    }
    for m in &missing {
        say(&format!("MISSING: {m}"));
    }
    Ok(1)
}

fn hook(args: &[String]) -> Result<i32, String> {
    let root = repo_root()?;
    let text = std::fs::read_to_string(root.join("stack.conf")).map_err(|_| "REFUSED: no stack.conf at the repository root (stack install)".to_string())?;
    let c = stack_plan::parse(&text)?;
    match args.first().map(String::as_str) {
        Some("pre-commit") => {
            if c.gates.is_empty() {
                return Ok(0);
            }
            let st = Command::new("assay").args(["gates", "--only", &c.gates.join(",")]).current_dir(&root).stdin(Stdio::null()).status().map_err(|e| format!("REFUSED: assay not on PATH ({e})"))?;
            Ok(if st.success() { 0 } else { 1 })
        }
        Some("commit-msg") => {
            let file = args.get(1).ok_or("REFUSED: commit-msg needs the message file")?;
            if !c.english_commits {
                return Ok(0);
            }
            let msg = std::fs::read(file).map_err(|e| format!("REFUSED: {file} unreadable ({e})"))?;
            let bad = stack_plan::foreign_lines(&msg);
            if bad.is_empty() {
                return Ok(0);
            }
            let lines: Vec<&[u8]> = msg.split(|b| *b == b'\n').collect();
            for n in &bad {
                say(&format!("line {n}: {}", String::from_utf8_lossy(lines[n - 1])));
            }
            say("REFUSED: this project's commit messages are English (stack.conf commit-language english)");
            Ok(1)
        }
        _ => Err("usage: stack hook pre-commit | stack hook commit-msg <file>".into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("install") => install(&args[1..]),
        Some("check") => check(),
        Some("hook") => hook(&args[1..]),
        _ => Err("usage: stack install --public|--private [--build-own <reason>] | stack check | stack hook <pre-commit|commit-msg file>".into()),
    };
    std::process::exit(match r {
        Ok(c) => c,
        Err(e) => {
            say(&e);
            1
        }
    });
}
