//! `stack`: puts and checks the fleet's mandatory stack in a Rust project (the repository holding the
//! current folder).
//!   stack install --public | --private [--build-own "<reason>"]   writes what is missing, never overwrites
//!   stack check                                                    0 = everything there and green, 1 = said
//!   stack hook pre-commit | stack hook commit-msg <file>           what the git hooks run
//!   stack publish <message file>                                   the tree as one public commit (see `publish`)
//!   stack release <message file> [--plan] [--for <project>=<message file>]... <folder>...   see `release`
//!   stack flaws [--into <file>] [<folder>...]                      known flaws of the third-party libraries (see `flaws`)
//!   stack copies [--into <file>] <place> <folder>...               a second copy of what exists here only (see `copies`)
//!   stack fleet [--hook] [--exceptions <file>] [--flaws <file>] [--copies <file> <place>] <folder>...   every Rust repository under the folders (see `fleet`)
//! What a project carries: `forge.conf` (compiles through forge) or a declared own build; `stack.conf`
//! (visibility, gates, commit language); `.githooks/pre-commit` running `assay gates [--skip <gates>]`;
//! `.githooks/commit-msg` refusing a non-English message where declared; `core.hooksPath`; hooks kept LF.
//! This file only assembles: every decision is in `stack-plan` (pure, tested).
#![forbid(unsafe_code)]

use stack_plan::{Build, StackConf};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

mod copies;
mod flaws;
mod release;

fn say(s: &str) {
    eprintln!("stack: {s}");
}

/// The variables that tie git to ONE repository (`git rev-parse --local-env-vars`), filled by `fleet` alone: it
/// visits OTHER repositories, and a caller's `GIT_INDEX_FILE` (a git hook, a bench's copy) would make each of them
/// answer from that one index. ⚠️ Never for the current repository: its pre-commit MUST read the index git hands it.
static VISITING: OnceLock<Vec<String>> = OnceLock::new();

/// From here on, git answers for the repository each call names (`VISITING`).
fn visiting(here: &Path) -> Result<(), String> {
    let tied = git(here, &["rev-parse", "--local-env-vars"]).ok_or("REFUSED: git does not name its per-repository variables")?;
    let _ = VISITING.set(tied.lines().map(str::to_string).collect());
    Ok(())
}

fn command(program: &str) -> Command {
    let mut c = Command::new(program);
    for v in VISITING.get().into_iter().flatten() {
        c.env_remove(v);
    }
    c
}

/// What a program that SUCCEEDED answered, trimmed; `None` = not started, or failed.
fn answer(c: &mut Command) -> Option<String> {
    let o = c.stdin(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    answer(command("git").args(args).current_dir(root))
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

/// The manifest whose `[profile]` sections Cargo reads: the one in `workdir` (a profile in a member is ignored).
fn root_manifest(root: &Path) -> Option<PathBuf> {
    workdir(root).map(|w| root.join(w).join("Cargo.toml"))
}

/// The stale git pins of the lock beside `manifest` (`stack_plan::stale_git_pins`); no lock = nothing pinned yet.
fn stale_pins_at(manifest: &Path) -> Vec<String> {
    let lock = manifest.with_file_name("Cargo.lock");
    std::fs::read_to_string(&lock)
        .map(|t| stack_plan::stale_git_pins(&t).into_iter().map(|s| format!("{s}: rewrite the commit after `#` too (git dependency moved by hand)")).collect())
        .unwrap_or_default()
}

fn hooks_dir(root: &Path) -> Option<PathBuf> {
    git(root, &["config", "core.hooksPath"]).filter(|s| !s.is_empty()).map(|p| root.join(p))
}

/// The hooks under `hooks` that git records without their execute bit (F22, `stack_plan::hooks_not_executable`).
fn hooks_not_executable(root: &Path, hooks: &Path) -> Vec<String> {
    git(root, &["ls-files", "-s", "--", &hooks.to_string_lossy()]).map(|s| stack_plan::hooks_not_executable(&s)).unwrap_or_default()
}

/// assay's gates (`assay gates --list`): THE list, never a copy in stack (`stack_plan::parse_gate_list`).
fn known_gates() -> Result<Vec<String>, String> {
    let o = command("assay").args(["gates", "--list"]).stdin(Stdio::null()).output().map_err(|e| format!("REFUSED: assay not on PATH ({e}): build it in the assay repository (forge build --release -p assay)"))?;
    let out = String::from_utf8_lossy(&o.stdout);
    if !o.status.success() {
        return Err(format!("REFUSED: `assay gates --list` failed ({}): install the current assay", out.trim()));
    }
    stack_plan::parse_gate_list(&out)
}

/// `stack.conf` of `root`, judged against assay's gates.
fn conf_at(root: &Path) -> Result<StackConf, String> {
    let text = std::fs::read_to_string(root.join("stack.conf")).map_err(|_| "REFUSED: no stack.conf at the repository root (stack install)".to_string())?;
    stack_plan::parse(&text, &known_gates()?)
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

/// What git tracks at the root of `root` (F34): a page never committed is seen by nobody.
fn root_names(root: &Path) -> Vec<String> {
    git(root, &["ls-files", "--", ":(glob)*"]).map(|s| s.lines().map(String::from).collect()).unwrap_or_default()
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
    let public = stack_plan::visibility(args)?;
    let build = stack_plan::install_build(args)?;
    let root = repo_root()?;
    let name = stack_plan::project_name(&root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let named = stack_plan::names_the_publisher(public, git(&root, &["config", "stack.publishUrl"]).as_deref());
    let mut done = Vec::new();
    if stack_plan::writes_forge_conf(&build, root.join("forge.conf").exists()) {
        let w = workdir(&root).ok_or_else(|| format!("REFUSED: no Cargo.toml in {} nor in a sub-folder: not a Rust project", root.display()))?;
        write_new(&root.join("forge.conf"), &format!("# Read by forge (one compile door for every Rust project); where builds live is the machine's own file.\nname {name}\nworkdir {w}\n"), &mut done)?;
    }
    if !root.join("stack.conf").exists() {
        let known = known_gates()?;
        let mut dirty = Vec::new();
        if !public {
            for g in &known {
                if let n @ 1.. = measure_gate(&root, g)? {
                    dirty.push((g.as_str(), n));
                }
            }
        }
        write_new(&root.join("stack.conf"), &stack_plan::initial_conf(public, &dirty, &build, named), &mut done)?;
    }
    // The bench (assay C29): written by assay from its ONE template, never copied from a sibling project.
    if !root.join("assay.conf").exists() {
        let o = Command::new("assay").arg("init").current_dir(&root).stdin(Stdio::null()).output().map_err(|e| format!("REFUSED: assay not on PATH ({e})"))?;
        let said = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if !o.status.success() {
            return Err(format!("REFUSED: assay init: {said}"));
        }
        done.push(said);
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
        if let Some(t) = stack_plan::hook_with_line(existing.as_deref(), hook, named) {
            write_new(&p, &t, &mut done)?;
        }
    }
    // A hook just written is not in git's records yet: added first, then every hook without its bit gets it.
    for hook in ["pre-commit", "commit-msg"].iter().map(|h| hooks.join(h)).filter(|p| p.starts_with(&root)) {
        git(&root, &["add", "--", &hook.to_string_lossy()]).ok_or_else(|| format!("REFUSED: git add {} failed", hook.display()))?;
    }
    for h in hooks_not_executable(&root, &hooks) {
        git(&root, &["add", "--chmod=+x", "--", &h]).ok_or_else(|| format!("REFUSED: git add --chmod=+x {h} failed"))?;
        done.push(format!("execute bit recorded: {h}"));
    }
    let attr = root.join(".gitattributes");
    if let Some(t) = stack_plan::attributes_with(std::fs::read_to_string(&attr).ok().as_deref()) {
        write_new(&attr, &t, &mut done)?;
    }
    let page = root.join("SECURITY.md");
    if let Some(text) = stack_plan::page_to_write(public, page.exists()) {
        write_new(&page, text, &mut done)?;
        git(&root, &["add", "--", "SECURITY.md"]).ok_or("REFUSED: git add SECURITY.md failed")?;
    }
    if let Some(m) = root_manifest(&root) {
        if let Some(t) = std::fs::read_to_string(&m).ok().and_then(|t| stack_plan::manifest_with_dev_libraries(&t)) {
            write_new(&m, &t, &mut done)?;
        }
        let c = m.with_file_name(".cargo").join("config.toml");
        if let Some(t) = stack_plan::config_with_denied_warnings(std::fs::read_to_string(&c).ok().as_deref()) {
            write_new(&c, &t, &mut done)?;
        }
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
    let (missing, notes) = missing_at(&root);
    for n in &notes {
        say(n);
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

/// One line per hook of `root` that git would skip on Linux and macOS: said by `stack check` and by the fleet,
/// for a Rust repository and for any other.
fn hook_gaps(root: &Path, hooks: &Path) -> Vec<String> {
    let gap = |h: &String| format!("{h} is recorded without its execute bit: git ignores it on Linux and macOS (git add --chmod=+x {h}; in a Rust project, stack install sets it)");
    hooks_not_executable(root, hooks).iter().map(gap).collect()
}

/// What the repository at `root` misses (empty = complete and green); `tell` prints its declared notes.
/// What the stack of `root` lacks, and the declared choices worth saying (`stack check` prints them, the fleet
/// does not): returned, never printed here, so one walk serves both callers.
fn missing_at(root: &Path) -> (Vec<String>, Vec<String>) {
    let root = root.to_path_buf();
    let mut notes: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let conf: Option<StackConf> = match std::fs::read_to_string(root.join("stack.conf")) {
        Err(_) => {
            missing.push("stack.conf (run: stack install --public|--private)".into());
            None
        }
        Ok(t) => {
            missing.extend(stack_plan::papers_missing(&t, &root_names(&root)).iter().map(|p| format!("a public project shows {p}")));
            match known_gates().and_then(|k| stack_plan::parse(&t, &k)) {
                Ok(c) => Some(c),
                Err(e) => {
                    missing.push(e);
                    None
                }
            }
        }
    };
    if let Some(c) = &conf {
        match &c.build {
            Build::Forge => match command("forge").arg("--check").current_dir(&root).stdin(Stdio::null()).output() {
                Ok(o) if o.status.success() => {}
                Ok(o) => missing.push(format!("forge.conf: {}", String::from_utf8_lossy(&o.stderr).trim())),
                Err(e) => missing.push(format!("forge not on PATH ({e})")),
            },
            Build::Own(r) => notes.push(format!("builds through its own script (declared): {r}")),
        }
        let o = command("assay").arg("gates").args(stack_plan::gate_args(c)).current_dir(&root).stdin(Stdio::null()).output();
        match o {
            Ok(o) if o.status.success() => {}
            Ok(o) => missing.push(format!("gates are red:\n{}", String::from_utf8_lossy(&o.stdout).trim_end())),
            Err(e) => missing.push(format!("assay not on PATH ({e})")),
        }
        if !c.skipped.is_empty() {
            notes.push(format!("gates NOT carried (declared): {} # {}", c.skipped.join(", "), c.skipped_reason.as_deref().unwrap_or("")));
        }
    }
    if !root.join("assay.conf").exists() {
        missing.push(stack_plan::BENCH_MISSING.into());
    }
    match hooks_dir(&root) {
        None => missing.push("core.hooksPath unset (the hooks never run)".into()),
        Some(d) => {
            for hook in ["pre-commit", "commit-msg"] {
                let t = std::fs::read_to_string(d.join(hook)).ok();
                if stack_plan::lacks_hook_line(t.as_deref(), hook) {
                    missing.push(format!("{} lacks the stack line", d.join(hook).display()));
                }
            }
            missing.extend(hook_gaps(&root, &d));
        }
    }
    for l in stack_plan::attributes_missing(std::fs::read_to_string(root.join(".gitattributes")).ok().as_deref()) {
        missing.push(format!(".gitattributes lacks `{l}` (stack install adds it)"));
    }
    match root_manifest(&root).map(|m| (std::fs::read_to_string(&m), m)) {
        None => missing.push("no Cargo.toml at the root nor in a sub-folder: not a Rust project".into()),
        Some((Err(e), m)) => missing.push(format!("{} unreadable ({e})", m.display())),
        Some((Ok(t), m)) => match stack_plan::dev_libraries(&t) {
            stack_plan::DevLibraries::Optimised => {}
            stack_plan::DevLibraries::Declared(r) => notes.push(format!("third-party libraries unoptimised in development (declared): {r}")),
            stack_plan::DevLibraries::Missing => missing.push(format!(
                "{} does not optimise its third-party libraries in development: `{}` with `opt-level = 3` (stack install adds it), or `opt-level = 0 # {} <reason>`",
                m.display(),
                stack_plan::DEV_LIBRARIES_SECTION,
                stack_plan::DEV_LIBRARIES_EXCEPTION
            )),
        },
    }
    if let Some(m) = root_manifest(&root) {
        missing.extend(stale_pins_at(&m));
        let tracked = git(&root, &["ls-files", "--", "*Cargo.toml"]).unwrap_or_default();
        let manifests: Vec<(String, String)> = tracked.lines().filter_map(|p| Some((p.to_string(), std::fs::read_to_string(root.join(p)).ok()?))).collect();
        let own = m.strip_prefix(&root).unwrap_or(&m).to_string_lossy().replace('\\', "/");
        missing.extend(stack_plan::pins_outside_root(&manifests, own.trim_start_matches("./")));
        let c = m.with_file_name(".cargo").join("config.toml");
        match stack_plan::warnings(std::fs::read_to_string(&c).ok().as_deref()) {
            stack_plan::Warnings::Denied => {}
            stack_plan::Warnings::Declared(r) => notes.push(format!("build warnings let through (declared): {r}")),
            stack_plan::Warnings::Missing => missing.push(format!(
                "{} does not deny build warnings as the CI does: `[build]` with `warnings = \"deny\"` (stack install adds it), or `warnings = \"warn\" # {} <reason>`",
                c.display(),
                stack_plan::WARNINGS_EXCEPTION
            )),
        }
    }
    (missing, notes)
}

/// A repository's folder name and place.
type Repo = (String, PathBuf);

/// The direct children of `dirs` that are git repositories: those tracking a Cargo.toml, then the others, with the one a
/// folder lives in. `visiting` first: git answers for each of them.
fn repositories(dirs: &[PathBuf]) -> Result<(Vec<Repo>, Vec<Repo>), String> {
    let (mut repos, mut others): (Vec<Repo>, Vec<Repo>) = (Vec::new(), Vec::new());
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for d in dirs {
        let mut here: Vec<PathBuf> = std::fs::read_dir(d).map_err(|e| format!("REFUSED: {} unreadable ({e})", d.display()))?.flatten().map(|e| e.path()).collect();
        here.sort();
        for p in here.into_iter().filter(|p| p.join(".git").exists()) {
            let manifests = git(&p, &["ls-files", "--", "*Cargo.toml"]).unwrap_or_default();
            if manifests.is_empty() { &mut others } else { &mut repos }.push((name(&p), p));
        }
        if let Some(top) = git(d, &["rev-parse", "--show-toplevel"]).map(|s| PathBuf::from(s.trim())) {
            if !others.iter().any(|(_, p)| *p == top) {
                others.push((name(&top), top));
            }
        }
    }
    Ok((repos, others))
}

/// `stack fleet [--exceptions <file>] [--flaws <file>] <folder>...`: every direct child of the folders that is a git
/// repository tracking a Cargo.toml must have its stack complete and green (`stack check`, gates
/// included, all repositories at once). The folders and the exception file are given by the caller,
/// NEVER written here (another machine, another user). Verdict and exception rules: `stack_plan::fleet_verdict`.
/// Every OTHER repository met, and the one a given folder lives in (a home folder under git), has its hooks'
/// execute bit checked (F22): no exception there, the repair is one command and changes no content.
/// `--hook`: for a session-start hook, whose harness reads stdout ONLY on exit 0 (Claude Code, Codex): the
/// verdict goes to stdout and the exit is 0, red or green, so the agent READS the red instead of losing it.
/// `--flaws <file>`: the last look for known flaws is read there, and a due one started apart (F33, no exception).
/// `--copies <file> <place>`: the same for the second copies kept under `<place>` (F35).
fn fleet(args: &[String]) -> Result<i32, String> {
    let (mut file, mut flaws, mut copies, mut dirs, mut hook) = (None, None, None, Vec::new(), false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--hook" {
            hook = true;
        } else if a == "--exceptions" {
            file = Some(it.next().ok_or("REFUSED: --exceptions needs its file")?);
        } else if a == "--flaws" {
            flaws = Some(it.next().ok_or("REFUSED: --flaws needs its file")?);
        } else if a == "--copies" {
            copies = Some(it.next().zip(it.next()).ok_or("REFUSED: --copies needs its file, then the place of the copies")?);
        } else {
            dirs.push(PathBuf::from(a));
        }
    }
    if dirs.is_empty() {
        return Err("REFUSED: give the folders holding the repositories (stack fleet <folder>...)".into());
    }
    let exceptions = match file {
        Some(f) => stack_plan::parse_fleet_exceptions(&std::fs::read_to_string(f).map_err(|e| format!("REFUSED: {f} unreadable ({e})"))?)?,
        None => Vec::new(),
    };
    visiting(&std::env::current_dir().map_err(|e| e.to_string())?)?;
    let (mut repos, others) = repositories(&dirs)?;
    without_copies(&mut repos);
    let found: Vec<(String, Vec<String>)> = std::thread::scope(|s| {
        let running: Vec<_> = repos.iter().map(|(n, p)| (n.clone(), s.spawn(move || missing_at(p).0))).collect();
        running.into_iter().map(|(n, h)| (n, h.join().unwrap_or_else(|_| vec!["the check panicked".into()]))).collect()
    });
    let gaps: Vec<String> = std::thread::scope(|s| {
        let look = |p: &Path| hooks_dir(p).map(|d| hook_gaps(p, &d)).unwrap_or_default();
        let running: Vec<_> = others.iter().map(|(n, p)| (n, s.spawn(move || look(p)))).collect();
        running.into_iter().flat_map(|(n, h)| h.join().unwrap_or_else(|_| vec!["the check panicked".into()]).into_iter().map(move |g| format!("{n}: {g}"))).collect()
    });
    let (mut red, excepted) = stack_plan::fleet_verdict(&found, &exceptions);
    red.extend(gaps);
    red.extend(cargo_door_gap());
    red.extend(flaws.map(|f| flaws::last_look("flaws", "known flaws of the libraries", f, None, &dirs)).unwrap_or_default());
    red.extend(copies.map(|(f, place)| flaws::last_look("copies", "second copies of the projects", f, Some(place), &dirs)).unwrap_or_default());
    let tell = |s: &str| if hook { println!("stack: {s}") } else { say(s) };
    for e in &excepted {
        tell(e);
    }
    for r in &red {
        tell(&format!("RED: {r}"));
    }
    if red.is_empty() {
        tell(&format!("fleet: {} Rust repositories, every stack complete and green; {} others, every hook runs on every system", found.len(), others.len()));
        return Ok(0);
    }
    tell("fleet RED: fix each line at its source (`stack install`, `stack check` in that repository), or add a typed exception line");
    Ok(if hook { 0 } else { 1 })
}

/// Takes out a linked copy (its `.git` is a file) of a repository met here: the bench's folder of mutants, a worktree. It holds
/// that repository at another moment, whose reds nobody has to repair. A copy whose repository is NOT met stays judged.
fn without_copies(repos: &mut Vec<Repo>) {
    let whole: Vec<PathBuf> = repos.iter().filter_map(|(_, p)| p.join(".git").canonicalize().ok().filter(|g| g.is_dir())).collect();
    let from = |p: &Path| git(p, &["rev-parse", "--git-common-dir"]).and_then(|s| p.join(s.trim()).canonicalize().ok());
    repos.retain(|(_, p)| p.join(".git").is_dir() || !from(p).is_some_and(|g| whole.contains(&g)));
}

/// The door of a cargo outside forge, installed beside this program, still named by the cargo config.
fn cargo_door_gap() -> Option<String> {
    let door = std::env::current_exe().ok()?.with_file_name(format!("{}{}", forge_decide::DOOR, std::env::consts::EXE_SUFFIX));
    let config = forge_decide::cargo_home(std::env::var_os("CARGO_HOME"), std::env::home_dir()).and_then(|h| std::fs::read_to_string(h.join("config.toml")).ok());
    forge_decide::door_gap(door.is_file(), config.as_deref())
}

fn hook(args: &[String]) -> Result<i32, String> {
    let root = repo_root()?;
    let c = conf_at(&root)?;
    match args.first().map(String::as_str) {
        // A repository without its bench is never mutation-proven: its commits are refused (assay C29).
        Some("pre-commit") if !root.join("assay.conf").exists() => {
            say(stack_plan::BENCH_MISSING);
            Ok(1)
        }
        Some("pre-commit") => {
            let stale = root_manifest(&root).map(|m| stale_pins_at(&m)).unwrap_or_default();
            for s in &stale {
                say(&format!("REFUSED: {s}"));
            }
            Ok(if stack_plan::pre_commit_passes(gates_pass(&root, &c)?, &stale) { 0 } else { 1 })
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

/// The project's gates (`assay gates [--skip ...]`) in `dir`, output shown: Ok(true) = clean.
fn gates_pass(dir: &Path, c: &StackConf) -> Result<bool, String> {
    let st = command("assay").arg("gates").args(stack_plan::gate_args(c)).current_dir(dir).stdin(Stdio::null()).status().map_err(|e| format!("REFUSED: assay not on PATH ({e})"))?;
    Ok(st.success())
}

/// git with the push token in its environment only (see `stack_plan::basic_auth`).
fn git_authed(root: &Path, header: &str, args: &[&str]) -> Result<(), String> {
    git_authed_out(root, header, args).map(|_| ())
}

/// `git_authed` that also returns what git printed (ls-remote).
fn git_authed_out(root: &Path, header: &str, args: &[&str]) -> Result<String, String> {
    let o = command("git").args(args).current_dir(root).stdin(Stdio::null()).stderr(Stdio::inherit())
        .envs([("GIT_CONFIG_COUNT", "1"), ("GIT_CONFIG_KEY_0", "http.extraHeader"), ("GIT_CONFIG_VALUE_0", header)])
        .output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err(format!("REFUSED: git {} failed (token, URL or network)", args[0])) }
}

/// `stack publish <message file>`: the current tree as ONE commit on top of the public main, under the
/// publishing identity. The working history NEVER leaves the machine (its authors and messages are
/// private). Nothing is pushed unless the tree AND the message pass every gate of the project.
/// Settings, required, never guessed: git config `stack.publishUrl`, `stack.publishName`,
/// `stack.publishEmail`; environment `STACK_PUBLISH_TOKEN` (never stored in git) and
/// `PERSONAL_DATA_GUARD_TERMS_FILE` (the private list the private-word gate reads).
fn publish(args: &[String]) -> Result<i32, String> {
    let root = repo_root()?;
    let file = args.first().ok_or("REFUSED: give the public commit message file (stack publish <file>)")?;
    let msg = std::fs::read_to_string(file).map_err(|e| format!("REFUSED: {file} unreadable ({e})"))?;
    publish_at(&root, &msg).map(|()| 0)
}

/// What the last mutation of `root` leaves unproven on HEAD (`stack_plan::mutation_refusal`); a project that mutates
/// nothing has no gap.
fn mutation_gap(root: &Path) -> Option<String> {
    let paths = stack_plan::mutate_paths(&std::fs::read_to_string(root.join("assay.conf")).unwrap_or_default());
    if paths.is_empty() {
        return None;
    }
    let state = git(root, &["rev-parse", "--git-dir"]).map(|d| root.join(d.trim()).join("assay").join("mutation-proof"));
    let proof = state.and_then(|p| std::fs::read_to_string(p).ok());
    let tree = proof.as_deref().and_then(|t| t.lines().next()).map(|t| t.trim().to_string()).unwrap_or_default();
    let mut args = vec!["diff", "--name-only", tree.as_str(), "HEAD", "--"];
    args.extend(paths.iter().map(String::as_str));
    let changed = git(root, &args).map(|o| stack_plan::named_lines(&o));
    stack_plan::mutation_refusal(proof.as_deref(), changed.as_deref())
}

/// The tests of the committed code, asked to assay, never guessed from a log (F26).
fn proof_gap(root: &Path) -> Option<String> {
    match command("assay").arg("proven").current_dir(root).stdin(Stdio::null()).stderr(Stdio::inherit()).output() {
        Ok(o) => stack_plan::proof_refusal(o.status.code(), &String::from_utf8_lossy(&o.stdout)),
        Err(e) => Some(format!("REFUSED: assay not on PATH ({e})")),
    }
}

/// What `gh` answers about the public CI, read with the PUBLICATION's own token: a machine where nobody logged `gh` in
/// publishes like any other (2027-01-01: refused on a new Linux machine that held the right token).
fn read_ci(token: &str, args: &[&str]) -> Option<String> {
    answer(command("gh").args(args).env("GH_TOKEN", token).stderr(Stdio::inherit()))
}

/// `publish` for a repository and a message already read (`release` calls it for each project it carries).
fn publish_at(root: &Path, msg: &str) -> Result<(), String> {
    let root = root.to_path_buf();
    let c = conf_at(&root)?;
    if !c.public {
        return Err("REFUSED: stack.conf declares this project private; only a public project is published".into());
    }
    let cfg = |k: &str| git(&root, &["config", k]).filter(|s| !s.is_empty()).ok_or_else(|| format!("REFUSED: git config {k} is unset"));
    let (url, name, email) = (cfg("stack.publishUrl")?, cfg("stack.publishName")?, cfg("stack.publishEmail")?);
    // Each repository has its own token: `stack.publishTokenVar` names the variable holding it, never the token.
    let var = cfg("stack.publishTokenVar").unwrap_or_else(|_| "STACK_PUBLISH_TOKEN".into());
    let token = stack_plan::token(&var, std::env::var(&var).ok())?;
    if !std::env::var_os("PERSONAL_DATA_GUARD_TERMS_FILE").is_some_and(|p| Path::new(&p).is_file()) {
        return Err("REFUSED: PERSONAL_DATA_GUARD_TERMS_FILE unset or unreadable (the private-word gate needs it)".into());
    }
    stack_plan::all_committed(git(&root, &["status", "--porcelain"]).as_deref(), "uncommitted changes: commit them first (the pre-commit hook judges them)")?;
    let trailers = stack_plan::private_trailers(msg);
    if !trailers.is_empty() {
        return Err(format!("REFUSED: message lines {trailers:?} name a co-author or a session: a public message carries neither"));
    }
    let foreign = stack_plan::foreign_lines(msg.as_bytes());
    if !foreign.is_empty() {
        return Err(format!("REFUSED: message lines {foreign:?} are not English"));
    }
    // The message is judged like a tracked file: a throwaway repository holding only that text.
    let scan = std::env::temp_dir().join(format!("stack-publish-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scan);
    std::fs::create_dir_all(&scan).map_err(|e| e.to_string())?;
    std::fs::write(scan.join("message.txt"), msg).map_err(|e| e.to_string())?;
    let judged = git(&scan, &["init", "-q"]).and(git(&scan, &["add", "message.txt"])).ok_or("REFUSED: cannot prepare the message check".to_string()).and_then(|_| gates_pass(&scan, &c));
    let _ = std::fs::remove_dir_all(&scan);
    if !judged? {
        return Err("REFUSED: the message fails the gates (read above)".into());
    }
    if !gates_pass(&root, &c)? {
        return Err("REFUSED: the tree fails the gates (read above)".into());
    }
    // A commit never waits for its mutation (2026-12-19): the publication refuses a tree its last proof did not cover.
    if let Some(r) = mutation_gap(&root).or_else(|| proof_gap(&root)) {
        return Err(r);
    }
    // No known flaw of a library is published (F33): fixed, or accepted in the project's own `deny.toml` with its reason.
    if let Some(r) = stack_plan::flaws_refusal(&flaws::flaws_at(&root)) {
        return Err(r);
    }
    // The public main's CI is READ before publishing on top of it (2026-12-17: admit's CI red for 4 publications,
    // seen by no one). Asked to GitHub through `gh` with the publication's own token; unreadable = refused, named.
    let slug = url.trim_end_matches(".git").trim_end_matches('/').rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/");
    let runs = read_ci(&token, &["run", "list", "-R", &slug, "-b", "main", "-L", "1", "--json", "conclusion,status,displayTitle,databaseId"])
        .ok_or_else(|| format!("REFUSED: the CI of {slug} is unreadable (`gh run list` failed): a publication never lands on an unread CI"))?;
    if let Some(r) = stack_plan::ci_refusal(&runs, msg) {
        let id = stack_plan::run_id(&runs).unwrap_or_default();
        let jobs = read_ci(&token, &["run", "view", &id, "-R", &slug, "--json", "jobs", "-q", stack_plan::RED_JOBS]).unwrap_or_default();
        match stack_plan::never_taken(&jobs) {
            Some(names) => say(&format!("the last public CI is not a red: no machine ever took {names} (0 step played)")),
            None => return Err(r),
        }
    }
    let header = stack_plan::basic_auth(&token);
    // A brand-new public repository has no main yet: the first publication is a root commit. Asked to the
    // remote (ls-remote), never inferred from a failed fetch (a bad token fails the same way).
    let heads = git_authed_out(&root, &header, &["ls-remote", &url, "refs/heads/main"])?;
    let parent = if heads.trim().is_empty() {
        None
    } else {
        git_authed(&root, &header, &["fetch", "-q", &url, "main"])?;
        let p = git(&root, &["rev-parse", "FETCH_HEAD"]).ok_or("REFUSED: no public main fetched")?;
        if git(&root, &["rev-parse", &format!("{p}^{{tree}}")]) == git(&root, &["rev-parse", "HEAD^{tree}"]) {
            return Err("REFUSED: nothing to publish: the public tree is already this one".into());
        }
        Some(p)
    };
    let mut tree_args = vec!["commit-tree", "HEAD^{tree}"];
    if let Some(p) = &parent {
        tree_args.extend(["-p", p.as_str()]);
    }
    let mut child = command("git").args(&tree_args).current_dir(&root)
        .envs([("GIT_AUTHOR_NAME", &name), ("GIT_AUTHOR_EMAIL", &email), ("GIT_COMMITTER_NAME", &name), ("GIT_COMMITTER_EMAIL", &email)])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    use std::io::Write;
    child.stdin.take().ok_or("no stdin")?.write_all(msg.as_bytes()).map_err(|e| e.to_string())?;
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    let commit = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if !o.status.success() || commit.is_empty() {
        return Err("REFUSED: git commit-tree failed".into());
    }
    git_authed(&root, &header, &["push", "-q", &url, &format!("{commit}:refs/heads/main")])?;
    say(&match &parent {
        Some(p) => format!("published {commit} on top of {p}"),
        None => format!("published {commit} as the first commit of {url}"),
    });
    Ok(())
}

/// `stack bump <crate>`: moves a git-pinned dependency to the commit its remote PUBLISHES (`git ls-remote <url> HEAD`,
/// never a local hash: a published commit differs from the local one), writes that `rev` in the root manifest, then
/// lets CARGO write the lock (`cargo update -p <crate>`) and checks the lock builds exactly that commit.
/// WARNING: never edit `rev` or the lock by hand again (2026-12-20: forge published twice on an older admit).
fn bump(args: &[String]) -> Result<i32, String> {
    let krate = args.first().ok_or("REFUSED: name the crate to move (stack bump <crate>)")?;
    bump_at(&repo_root()?, krate).map(|()| 0)
}

/// One git pin as it is now: its manifest text, its url, the commit pinned and the commit its url publishes.
struct Pin {
    text: String,
    url: String,
    pinned: String,
    published: String,
    lock: PathBuf,
}

impl Pin {
    fn built(&self) -> bool {
        std::fs::read_to_string(&self.lock).is_ok_and(|l| stack_plan::lock_builds(&l, &self.url, &self.published))
    }

    fn current(&self) -> bool {
        stack_plan::bump_done(&self.pinned, &self.published, self.built())
    }
}

fn pin_state(manifest: &Path, krate: &str) -> Result<Pin, String> {
    let text = std::fs::read_to_string(manifest).map_err(|e| format!("REFUSED: {} unreadable ({e})", manifest.display()))?;
    let (_, url, pinned) = stack_plan::git_pin(&text, krate).ok_or_else(|| format!("REFUSED: {krate} is not pinned by `git` + `rev` in {}", manifest.display()))?;
    let dir = manifest.parent().unwrap_or(manifest);
    let remote = git(dir, &["ls-remote", &url, "HEAD"]).ok_or_else(|| format!("REFUSED: git ls-remote {url} failed"))?;
    let published = stack_plan::published_head(&remote).ok_or_else(|| format!("REFUSED: {url} publishes no HEAD commit"))?;
    Ok(Pin { text, url, pinned, published, lock: dir.join("Cargo.lock") })
}

fn bump_at(root: &Path, krate: &str) -> Result<(), String> {
    let manifest = root_manifest(root).ok_or("REFUSED: no Cargo.toml here")?;
    let pin = pin_state(&manifest, krate)?;
    let (old, new) = (&pin.pinned, &pin.published);
    if pin.current() {
        say(&format!("{krate} already pins and builds the published {new}"));
        return Ok(());
    }
    let moved = stack_plan::manifest_with_rev(&pin.text, krate, new).ok_or("REFUSED: the pin line could not be rewritten")?;
    std::fs::write(&manifest, moved).map_err(|e| format!("REFUSED: {} unwritable ({e})", manifest.display()))?;
    let ok = command("cargo").args(["update", "-q", "-p", krate]).current_dir(manifest.parent().unwrap_or(root)).stdin(Stdio::null()).status().is_ok_and(|s| s.success());
    if stack_plan::bump_holds(ok, pin.built()) {
        say(&format!("{krate}: {old} -> {new} (published), Cargo.lock written by cargo"));
        return Ok(());
    }
    let _ = std::fs::write(&manifest, &pin.text);
    Err(format!("REFUSED: cargo did not resolve {krate} to {new} (manifest put back; the lock may need `cargo update -p {krate}`)"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("install") => install(&args[1..]),
        Some("check") => check(),
        Some("hook") => hook(&args[1..]),
        Some("publish") => publish(&args[1..]),
        Some("bump") => bump(&args[1..]),
        Some("release") => release::release(&args[1..]),
        Some("fleet") => fleet(&args[1..]),
        Some("flaws") => flaws::flaws(&args[1..]),
        Some("copies") => copies::copies(&args[1..]),
        _ => Err("usage: stack install --public|--private [--build-own <reason>] | stack check | stack hook <pre-commit|commit-msg file> | stack publish <message file> | stack bump <crate> | stack release <message file> [--plan] [--for <project>=<message file>]... <folder>... | stack flaws [--into <file>] [<folder>...] | stack copies [--into <file>] <place> <folder>... | stack fleet [--hook] [--exceptions <file>] [--flaws <file>] [--copies <file> <place>] <folder>...".into()),
    };
    std::process::exit(match r {
        Ok(c) => c,
        Err(e) => {
            say(&e);
            1
        }
    });
}
