//! The stack's PURE decisions: what a Rust project of the fleet must carry, read from its `stack.conf`,
//! and how a git hook gets the stack's line without losing what it already does.
//! No I/O here: every input is a value, so every rule is tested without a repository.
//! WARNING: a PUBLIC project carries EVERY shared gate and English commit messages, no exception key can
//! lower that (a public history cannot be taken back). A private project names the gates it SKIPS, each
//! with its reason; every other gate applies, so a gate added to assay later covers every project at once.
//! 🛑 The list of gates is NEVER written here: it is `assay gates --list` (assay's `GATES`), passed in as
//! `known`. A copy here drifted once already; a second list is a second source and is forbidden.
#![forbid(unsafe_code)]

/// Every key of `stack.conf`, closed list, every key required.
pub const KEYS: [&str; 4] = ["visibility", "gates", "commit-language", "build"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Build {
    /// The project compiles through forge (`forge.conf` required).
    Forge,
    /// Declared exception: the project compiles through its own script, with the reason and the way out.
    Own(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackConf {
    pub public: bool,
    /// The gates the project skips (`gates all except a,b # reason`); empty = every gate of assay.
    pub skipped: Vec<String>,
    /// Commit messages must be English.
    pub english_commits: bool,
    pub build: Build,
    /// Why a private project skips gates: the text after `#` on the `gates` line (required then).
    pub skipped_reason: Option<String>,
}

/// The arguments after `assay gates` for this project: none (every gate) or `--skip a,b`.
pub fn gate_args(c: &StackConf) -> Vec<String> {
    if c.skipped.is_empty() { Vec::new() } else { vec!["--skip".into(), c.skipped.join(",")] }
}

/// assay's gates as `assay gates --list` prints them (one per line); none = refused (nothing would be judged).
pub fn parse_gate_list(text: &str) -> Result<Vec<String>, String> {
    let g: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    if g.is_empty() || g.iter().any(|x| !x.chars().all(|c| c.is_ascii_lowercase() || c == '-')) {
        return Err(format!("REFUSED: `assay gates --list` gave no gate list ({:?}): install the current assay", text.trim()));
    }
    Ok(g)
}

/// Parses `stack.conf`: `<key> <value>` per line, `#` comment. `gates` is `all` or `all except a,b`; on that
/// line the comment IS the reason a private project skips gates (required then). `known` = assay's gates.
/// A skipped gate assay does not know is REFUSED (a dead skip, or a typo that would judge nothing less).
pub fn parse(text: &str, known: &[String]) -> Result<StackConf, String> {
    let mut seen: Vec<(&str, String, Option<String>)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let (body, comment) = match raw.split_once('#') {
            Some((b, c)) => (b.trim(), Some(c.trim().to_string()).filter(|c| !c.is_empty())),
            None => (raw.trim(), None),
        };
        if body.is_empty() {
            continue;
        }
        let Some((k, v)) = body.split_once(char::is_whitespace) else {
            return Err(format!("REFUSED: stack.conf line {}: \"{body}\" has no value", i + 1));
        };
        let Some(key) = KEYS.iter().find(|x| **x == k) else {
            return Err(format!("REFUSED: stack.conf line {}: unknown key \"{k}\" (known: {})", i + 1, KEYS.join(", ")));
        };
        if seen.iter().any(|(s, _, _)| s == key) {
            return Err(format!("REFUSED: stack.conf line {}: \"{k}\" declared twice", i + 1));
        }
        seen.push((key, v.trim().to_string(), comment));
    }
    let get = |k: &str| seen.iter().find(|(s, _, _)| *s == k).map(|(_, v, c)| (v.clone(), c.clone())).ok_or_else(|| format!("REFUSED: stack.conf: \"{k}\" missing (every key is required)"));
    let public = match get("visibility")?.0.as_str() {
        "public" => true,
        "private" => false,
        v => return Err(format!("REFUSED: stack.conf: visibility \"{v}\" is public or private")),
    };
    let (gates_text, gates_comment) = get("gates")?;
    let skipped: Vec<String> = match gates_text.strip_prefix("all") {
        Some("") => Vec::new(),
        Some(rest) if rest.trim_start().starts_with("except ") => rest.trim_start()["except ".len()..].split(',').map(|g| g.trim().to_string()).collect(),
        _ => return Err(format!("REFUSED: stack.conf: gates \"{gates_text}\" is `all` or `all except a,b` (a project names what it skips, never what it carries: a new gate then applies everywhere)")),
    };
    for g in &skipped {
        if !known.contains(g) {
            return Err(format!("REFUSED: stack.conf: unknown gate \"{g}\" (one of: {})", known.join(", ")));
        }
    }
    if !skipped.is_empty() && known.iter().all(|k| skipped.contains(k)) {
        return Err("REFUSED: stack.conf: every gate skipped (nothing would be judged)".into());
    }
    let english_commits = match get("commit-language")?.0.as_str() {
        "english" => true,
        "any" => false,
        v => return Err(format!("REFUSED: stack.conf: commit-language \"{v}\" is english or any")),
    };
    let build = match get("build")? {
        (v, _) if v == "forge" => Build::Forge,
        (v, reason) if v == "own" => Build::Own(reason.ok_or("REFUSED: stack.conf: `build own` needs its reason after # (which script, and when it moves to forge)")?),
        (v, _) => return Err(format!("REFUSED: stack.conf: build \"{v}\" is forge or own")),
    };
    if public && (!skipped.is_empty() || !english_commits) {
        return Err(format!("REFUSED: stack.conf: a public project carries every gate and English commits (missing: {})", if skipped.is_empty() { "commit-language english".to_string() } else { skipped.join(", ") }));
    }
    if !skipped.is_empty() && gates_comment.is_none() {
        return Err(format!("REFUSED: stack.conf: gates {} skipped without a reason after # on the gates line", skipped.join(", ")));
    }
    Ok(StackConf { public, english_commits, build, skipped_reason: if skipped.is_empty() { None } else { gates_comment }, skipped })
}

/// Where forge and stack are published: a contributor without `stack` installs it from there.
pub const URL: &str = "https://github.com/zenonlab/forge";

/// The line the stack puts in a hook (one per hook). Fails closed: no `stack` on PATH = refused, said.
pub fn hook_line(hook: &str) -> String {
    let arg = if hook == "commit-msg" { " \"$1\"" } else { "" };
    format!("stack hook {hook}{arg} || {{ echo \"{hook} REFUSED by the stack (read above; no stack on PATH? cargo install --git {URL} stack)\" >&2; exit 1; }}", URL = URL)
}

fn is_stack_line(l: &str, hook: &str) -> bool {
    l.trim_start().starts_with(&format!("stack hook {hook}"))
}

/// The hook file with the stack's line: `None` = already there (nothing to write). A hook that exists keeps
/// every line it has; the stack's line goes at the end, before a final `exit 0` if the hook ends with one.
pub fn hook_with_line(existing: Option<&str>, hook: &str) -> Option<String> {
    let line = hook_line(hook);
    match existing {
        None => Some(format!("#!/bin/sh\n# The project stack ({}, `stack check`): personal-data gates and English where declared.\n{line}\n", URL)),
        Some(t) if t.lines().any(|l| l.trim() == line) => None,
        // ⚠️ An OLDER stack line (same `stack hook <hook>` start, other text) is REPLACED in place, never
        // doubled: two lines would run the gates twice and the stale one would keep a dead install hint.
        Some(t) if t.lines().any(|l| is_stack_line(l, hook)) => {
            let lines: Vec<String> = t.lines().map(|l| if is_stack_line(l, hook) { line.clone() } else { l.to_string() }).collect();
            Some(lines.join("\n") + "\n")
        }
        Some(t) => {
            let mut lines: Vec<&str> = t.lines().collect();
            let at = match lines.iter().rposition(|l| !l.trim().is_empty()) {
                Some(i) if lines[i].trim() == "exit 0" => i,
                _ => lines.len(),
            };
            lines.insert(at, &line);
            Some(lines.join("\n") + "\n")
        }
    }
}

/// `.gitattributes` lines every project carries: hooks in LF (a CRLF hook breaks `sh` on a Windows clone), and the
/// sources, docs and manifests in LF on EVERY system: a test that reads its own source (`include_str!`) sees the
/// same bytes everywhere (2026-12-17: admit's CI red on Windows for days, a source split on "\n" in a CRLF checkout).
pub const ATTRIBUTES_LINES: [&str; 4] = [".githooks/* text eol=lf", "*.rs text eol=lf", "*.md text eol=lf", "*.toml text eol=lf"];

/// The lines of `ATTRIBUTES_LINES` the file lacks.
pub fn attributes_missing(existing: Option<&str>) -> Vec<&'static str> {
    let t = existing.unwrap_or("");
    ATTRIBUTES_LINES.iter().copied().filter(|l| !t.lines().any(|x| x.trim() == *l)).collect()
}

/// The file with every missing line appended; `None` = nothing missing.
pub fn attributes_with(existing: Option<&str>) -> Option<String> {
    let missing = attributes_missing(existing);
    if missing.is_empty() {
        return None;
    }
    let mut t = existing.unwrap_or("").to_string();
    if !t.is_empty() && !t.ends_with('\n') {
        t.push('\n');
    }
    for l in missing {
        t.push_str(l);
        t.push('\n');
    }
    Some(t)
}

/// The section of the root manifest that compiles every THIRD-PARTY library of the project (Cargo's per-package
/// profile; the project's own crates are members, never matched by `*`).
pub const DEV_LIBRARIES_SECTION: &str = "[profile.dev.package.\"*\"]";
/// The comment that declares libraries left unoptimised on purpose: `opt-level = 0 # libraries-debug: <reason>`.
pub const DEV_LIBRARIES_EXCEPTION: &str = "libraries-debug:";

/// How the project's development build compiles its third-party libraries (DESIGN, operator 2026-12-18: « remove
/// the class for life »). Unoptimised, a heavy library (renderer, text layout, parser, codec) slows every test that
/// uses it, in silence: the coquille's render tests overran 9 s. Optimised, the cost is paid once (libraries are
/// cached and rarely change) and our own crates keep their fast debug build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevLibraries {
    Optimised,
    /// Left unoptimised on purpose, with its reason (typed exception, read where the setting lives).
    Declared(String),
    /// No optimisation, or `opt-level = 0` without its reason.
    Missing,
}

/// Reads the root manifest (`Cargo.toml` text): the `opt-level` of `DEV_LIBRARIES_SECTION`.
pub fn dev_libraries(manifest: &str) -> DevLibraries {
    let mut inside = false;
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            inside = line.split('#').next().unwrap_or("").trim() == DEV_LIBRARIES_SECTION;
            continue;
        }
        if !inside {
            continue;
        }
        let (body, comment) = match line.split_once('#') {
            Some((b, c)) => (b.trim(), c.trim()),
            None => (line, ""),
        };
        let Some((k, v)) = body.split_once('=') else { continue };
        if k.trim() != "opt-level" {
            continue;
        }
        let v = v.trim().trim_matches('"');
        if v != "0" {
            return DevLibraries::Optimised;
        }
        return match comment.strip_prefix(DEV_LIBRARIES_EXCEPTION).map(str::trim) {
            Some(r) if !r.is_empty() => DevLibraries::Declared(r.to_string()),
            _ => DevLibraries::Missing,
        };
    }
    DevLibraries::Missing
}

/// Every git dependency pinned to a full commit (`rev = "<40 hex>"`) whose `Cargo.lock` builds ANOTHER commit
/// (`source = "git+<url>?rev=<R>#<C>"`, C != R): one line per such pin. Paid 2026-12-20: forge was published
/// twice saying it moved admit's `rev`, while its lock still built the older admit (only `rev=` had been
/// rewritten, never the commit after `#`; cargo trusts the lock while the `rev` text matches).
/// WARNING: never judged by cargo itself here (a `cargo` run per commit costs seconds): the lock's own text.
pub fn stale_git_pins(lock: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in lock.lines() {
        let Some(src) = raw.trim().strip_prefix("source = \"git+").and_then(|s| s.strip_suffix('"')) else { continue };
        let Some((url_rev, built)) = src.split_once('#') else { continue };
        let Some((url, rev)) = url_rev.split_once("?rev=") else { continue };
        let full = rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit());
        if full && rev != built {
            let line = format!("{url} pins rev {rev} but Cargo.lock builds {built}");
            if !out.contains(&line) {
                out.push(line);
            }
        }
    }
    out
}

/// The manifest line that pins `krate` to a git commit: `krate = { git = "<url>", rev = "<rev>", ... }`.
/// Returns (line index, url, rev). `None`: the crate is not pinned by git in this manifest.
pub fn git_pin(manifest: &str, krate: &str) -> Option<(usize, String, String)> {
    let quoted = |line: &str, key: &str| -> Option<String> {
        let at = line.find(&format!("{key} = \""))? + key.len() + 4;
        Some(line[at..].split('"').next()?.to_string())
    };
    manifest.lines().enumerate().find_map(|(i, raw)| {
        let line = raw.split('#').next().unwrap_or("").trim();
        let (name, rest) = line.split_once('=')?;
        if name.trim() != krate || !rest.trim_start().starts_with('{') {
            return None;
        }
        Some((i, quoted(rest, "git")?, quoted(rest, "rev")?))
    })
}

/// The manifest with `krate`'s git `rev` set to `rev` (that one line, every other byte kept). `None`: not pinned.
/// WARNING: the lock is never written here: cargo resolves it (`stack bump`), a hand-written lock builds old code.
pub fn manifest_with_rev(manifest: &str, krate: &str, rev: &str) -> Option<String> {
    let (i, _, old) = git_pin(manifest, krate)?;
    let mut out = String::with_capacity(manifest.len());
    for (n, line) in manifest.split_inclusive('\n').enumerate() {
        if n == i {
            out.push_str(&line.replacen(&format!("rev = \"{old}\""), &format!("rev = \"{rev}\""), 1));
        } else {
            out.push_str(line);
        }
    }
    Some(out)
}

/// The commit a remote publishes, read from `git ls-remote <url> HEAD`: the full hash on the `HEAD` line.
pub fn published_head(ls_remote: &str) -> Option<String> {
    ls_remote.lines().find_map(|l| {
        let (hash, name) = l.split_once(char::is_whitespace)?;
        (name.trim() == "HEAD" && hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_string())
    })
}

/// Whether the lock builds exactly `rev` for the pin from `url` (`source = "git+<url>?rev=<rev>#<rev>"`).
pub fn lock_builds(lock: &str, url: &str, rev: &str) -> bool {
    lock.contains(&format!("source = \"git+{url}?rev={rev}#{rev}\""))
}

/// Whether `stack bump` has nothing to do: the manifest already pins the published commit AND the lock builds it.
/// A right `rev` with a stale lock still moves (2026-12-20: only `rev` was rewritten, cargo kept the old commit).
pub fn bump_done(pinned: &str, published: &str, lock_builds_published: bool) -> bool {
    pinned == published && lock_builds_published
}

/// Whether a bump holds: cargo succeeded AND the lock now builds the published commit. Either one missing puts the
/// manifest back: a pin cargo did not follow is the stale lock this command exists to prevent.
pub fn bump_holds(cargo_ok: bool, lock_builds_published: bool) -> bool {
    cargo_ok && lock_builds_published
}

/// The pre-commit verdict: the common gates green AND no stale git pin (`stale_git_pins`). Never one without the other.
pub fn pre_commit_passes(gates_green: bool, stale_pins: &[String]) -> bool {
    gates_green && stale_pins.is_empty()
}

/// Where the project's build warnings are judged: cargo's own setting `build.warnings`, read by EVERY cargo run in
/// the project (forge locally, the CI's plain `cargo`). Measured 2026-12-20 on cargo 1.99: `deny` stops the build on
/// a warning of the project's own crates, and unlike `RUSTFLAGS=-D warnings` it never invalidates the cache.
/// WARNING: never a forge flag or a CI-only `RUSTFLAGS` again: the CI refused warnings the local build let through.
pub const WARNINGS_CONFIG: &str = ".cargo/config.toml"; // stack builds it as `.cargo` then `config.toml` (one separator per system)
/// The comment that declares warnings let through on purpose: `warnings = "warn" # warnings-allowed: <reason>`.
pub const WARNINGS_EXCEPTION: &str = "warnings-allowed:";

/// How the project's builds treat a warning (operator 2026-12-20: « local judges as the CI does »).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Warnings {
    Denied,
    /// Let through on purpose, with its reason.
    Declared(String),
    /// No `build.warnings = "deny"`, or another value without its reason.
    Missing,
}

/// Reads `WARNINGS_CONFIG` (`None` = no file): the `warnings` key of its `[build]` table.
pub fn warnings(config: Option<&str>) -> Warnings {
    let mut inside = false;
    for raw in config.unwrap_or("").lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            inside = line.split('#').next().unwrap_or("").trim() == "[build]";
            continue;
        }
        let (body, comment) = match line.split_once('#') {
            Some((b, c)) => (b.trim(), c.trim()),
            None => (line, ""),
        };
        let Some((k, v)) = body.split_once('=') else { continue };
        let k = k.trim();
        if !(inside && k == "warnings" || !inside && k == "build.warnings") {
            continue;
        }
        if v.trim().trim_matches('"') == "deny" {
            return Warnings::Denied;
        }
        return match comment.strip_prefix(WARNINGS_EXCEPTION).map(str::trim) {
            Some(r) if !r.is_empty() => Warnings::Declared(r.to_string()),
            _ => Warnings::Missing,
        };
    }
    Warnings::Missing
}

/// The config with `build.warnings = "deny"` added; `None` = nothing to add (denied, declared, or a `warnings`
/// line `stack` will not overwrite: `stack check` names it).
pub fn config_with_denied_warnings(config: Option<&str>) -> Option<String> {
    let t = config.unwrap_or("");
    if warnings(config) != Warnings::Missing || t.lines().any(|l| l.split('#').next().unwrap_or("").split('=').next().unwrap_or("").trim().ends_with("warnings")) {
        return None;
    }
    let lines: Vec<&str> = t.lines().collect();
    let mut out = String::new();
    match lines.iter().position(|l| l.trim().split('#').next().unwrap_or("").trim() == "[build]") {
        Some(h) => {
            for (i, l) in lines.iter().enumerate() {
                out.push_str(l);
                out.push('\n');
                if i == h {
                    out.push_str("warnings = \"deny\"\n");
                }
            }
        }
        None => {
            out.push_str(t);
            if !t.is_empty() && !t.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("[build]\nwarnings = \"deny\"\n");
        }
    }
    Some(out)
}

/// The manifest with its third-party libraries optimised in development; `None` = nothing to add (already
/// optimised, declared, or an `opt-level` line `stack` will not overwrite: `stack check` names it).
pub fn manifest_with_dev_libraries(manifest: &str) -> Option<String> {
    if dev_libraries(manifest) != DevLibraries::Missing {
        return None;
    }
    let lines: Vec<&str> = manifest.lines().collect();
    let header = lines.iter().position(|l| l.trim().split('#').next().unwrap_or("").trim() == DEV_LIBRARIES_SECTION);
    let mut out = String::new();
    match header {
        Some(h) => {
            let end = lines[h + 1..].iter().position(|l| l.trim().starts_with('[')).map_or(lines.len(), |k| h + 1 + k);
            if lines[h + 1..end].iter().any(|l| l.split('#').next().unwrap_or("").split('=').next().unwrap_or("").trim() == "opt-level") {
                return None;
            }
            for (i, l) in lines.iter().enumerate() {
                out.push_str(l);
                out.push('\n');
                if i == h {
                    out.push_str("opt-level = 3\n");
                }
            }
        }
        None => {
            out.push_str(manifest);
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("\n# Every third-party library optimised in development, our crates stay a fast debug build (stack).\n");
            out.push_str(DEV_LIBRARIES_SECTION);
            out.push_str("\nopt-level = 3\n");
        }
    }
    Some(out)
}

/// CI of the public main (DESIGN: a red CI is read before the next publication, never discovered days later).
/// `runs` = the JSON of `gh run list --json conclusion,status,displayTitle -L 1` for main. A finished run that
/// failed blocks the publication unless the message says it fixes it (a `Fixes-CI:` line naming the red);
/// a running or green run, or no run yet, never blocks.
pub fn ci_refusal(runs: &str, message: &str) -> Option<String> {
    let field = |k: &str| runs.split(&format!("\"{k}\":\"")).nth(1).and_then(|r| r.split('"').next()).unwrap_or("");
    let red = ["failure", "timed_out", "startup_failure", "cancelled"].contains(&field("conclusion"));
    let declared = message.lines().any(|l| l.starts_with("Fixes-CI:") && l.len() > "Fixes-CI:".len() + 1);
    (red && !declared).then(|| {
        format!(
            "REFUSED: the public main's CI is red ({}: « {} »): fix it first, then publish with a `Fixes-CI: <the red>` line",
            field("conclusion"),
            field("displayTitle")
        )
    })
}

/// The `mutate-paths` patterns of an `assay.conf` (git pathspecs): empty = the project mutates nothing.
pub fn mutate_paths(assay_conf: &str) -> Vec<String> {
    assay_conf.lines().filter_map(|l| l.trim().strip_prefix("mutate-paths ")).flat_map(|v| v.split_whitespace().map(String::from)).collect()
}

/// Why a publication is refused for its mutation proof, or `None`. Since 2026-12-19 a commit never waits for its
/// mutation (it runs in the background): the PUBLICATION is where an unproven tree stops. `proof` = the text of
/// `.git/assay/mutation-proof` (line 1 its tree; `blind`/`unbuilt` lines = hunks no test saw), `None` = absent;
/// `changed` = the mutated files that differ between that tree and HEAD, `None` = not measurable (refused, never
/// guessed). 🛑 Never let a missing proof, a blind hunk or code changed since the proof publish.
pub fn mutation_refusal(proof: Option<&str>, changed: Option<&[String]>) -> Option<String> {
    let how = "start `assay start --mutate auto`, read `assay status` once it is done, then publish again";
    let Some(text) = proof.filter(|t| !t.lines().next().unwrap_or("").trim().is_empty()) else {
        return Some(format!("REFUSED: no mutation proof in this repository: {how}"));
    };
    let unproven: Vec<&str> = text.lines().filter(|l| l.starts_with("blind ") || l.starts_with("unbuilt ")).collect();
    if !unproven.is_empty() {
        return Some(format!("REFUSED: the last mutation saw hunks no test catches ({}): write their tests, then {how}", unproven.join("; ")));
    }
    match changed {
        None => Some(format!("REFUSED: cannot compare the proven tree with HEAD: {how}")),
        Some(c) if !c.is_empty() => Some(format!("REFUSED: code changed since the last mutation proof ({}): {how}", c.join(", "))),
        Some(_) => None,
    }
}

/// Lines (1-based) of a commit message that are not English: a Latin letter with a diacritic, matched by
/// BYTES (UTF-8 lead bytes 0xC3-0xC5), comment lines (`#`) ignored. Same rule as assay's commit-msg hook.
pub fn foreign_lines(message: &[u8]) -> Vec<usize> {
    message
        .split(|b| *b == b'\n')
        .enumerate()
        .filter(|(_, l)| l.first() != Some(&b'#') && l.iter().any(|b| (0xC3..=0xC5).contains(b)))
        .map(|(i, _)| i + 1)
        .collect()
}

/// Lines (1-based) of a public commit message naming a co-author or a session (`Co-Authored-By:`,
/// `<word>-Session:`, any case): a public commit carries the publishing identity only.
pub fn private_trailers(message: &str) -> Vec<usize> {
    message
        .lines()
        .enumerate()
        .filter(|(_, l)| {
            let l = l.to_ascii_lowercase();
            l.starts_with("co-authored-by:") || l.split_once(':').is_some_and(|(k, _)| k.ends_with("-session") && k.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        })
        .map(|(i, _)| i + 1)
        .collect()
}

/// The HTTP header git sends to push with a token (GitHub's `x-access-token` basic form).
/// ⚠️ It travels through `GIT_CONFIG_*` variables, NEVER a `-c` argument: an argument is readable by every
/// process of the machine (process list), the environment of a child is not.
pub fn basic_auth(token: &str) -> String {
    format!("Authorization: Basic {}", base64(format!("x-access-token:{token}").as_bytes()))
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// The project name forge and the stack give a folder: letters, digits, `-`, `_` kept, others `-`.
pub fn project_name(folder: &str) -> String {
    folder.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' }).collect()
}

/// `stack.conf` written by `stack install`. A private project skips the gates that are NOT clean today, with
/// their measured count as the reason, for its owner to clean up; every other gate applies (`all`).
pub fn initial_conf(public: bool, dirty: &[(&str, usize)], build: &Build) -> String {
    let (gates, reason) = if public || dirty.is_empty() {
        ("all".to_string(), String::new())
    } else {
        (
            format!("all except {}", dirty.iter().map(|(g, _)| *g).collect::<Vec<_>>().join(",")),
            format!(" # not clean at install: {}", dirty.iter().map(|(g, n)| format!("{g} {n} finding(s)")).collect::<Vec<_>>().join(", ")),
        )
    };
    let build = match build {
        Build::Forge => "forge".to_string(),
        Build::Own(r) => format!("own # {r}"),
    };
    format!(
        "# Read by `stack` (https://github.com/zenonlab/forge): what this project carries. `stack check` says what is missing.\nvisibility {}\ngates {gates}{reason}\ncommit-language {}\nbuild {build}\n",
        if public { "public" } else { "private" },
        if public { "english" } else { "any" }
    )
}

/// The ONLY reasons a fleet repository may stay without a complete, green stack (closed list).
/// `protection`: a protective guard whose owner must say yes before anything is placed in it.
pub const FLEET_EXCEPTION_TYPES: [&str; 1] = ["protection"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FleetException {
    /// The repository's folder name.
    pub repo: String,
    pub kind: String,
    pub reason: String,
}

/// Parses the fleet exception file: `<repository folder> <type> <reason>` per line, `#` comments.
/// An unknown type, a missing reason or a repository named twice is REFUSED, never skipped.
pub fn parse_fleet_exceptions(text: &str) -> Result<Vec<FleetException>, String> {
    let mut out: Vec<FleetException> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut it = l.splitn(3, char::is_whitespace);
        let (repo, kind, reason) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or("").trim());
        if !FLEET_EXCEPTION_TYPES.contains(&kind) {
            return Err(format!("REFUSED: exception line {}: type `{kind}` is not one of {FLEET_EXCEPTION_TYPES:?}", n + 1));
        }
        if reason.is_empty() {
            return Err(format!("REFUSED: exception line {}: `{repo}` has no reason", n + 1));
        }
        if out.iter().any(|e| e.repo == repo) {
            return Err(format!("REFUSED: exception line {}: `{repo}` is named twice", n + 1));
        }
        out.push(FleetException { repo: repo.into(), kind: kind.into(), reason: reason.into() });
    }
    Ok(out)
}

/// The fleet verdict. `found`: every Rust repository met (folder name, what it misses; empty = complete
/// and green). Returns (red lines, excepted lines). RED: a repository missing something without an
/// exception; an exception for a repository that is complete (dead) or was not found (dead); a folder name
/// met twice under an exception (ambiguous); and NO Rust repository at all (a check that measured nothing).
pub fn fleet_verdict(found: &[(String, Vec<String>)], exceptions: &[FleetException]) -> (Vec<String>, Vec<String>) {
    let (mut red, mut excepted) = (Vec::new(), Vec::new());
    if found.is_empty() {
        red.push("no Rust repository found under the folders given: the check measured nothing".to_string());
    }
    for (repo, missing) in found {
        match exceptions.iter().find(|e| &e.repo == repo) {
            Some(_) if found.iter().filter(|(r, _)| r == repo).count() > 1 => red.push(format!("{repo}: two repositories carry this name, the exception cannot tell which")),
            Some(e) if missing.is_empty() => red.push(format!("{repo}: dead exception ({}: {}): the repository is complete, remove the line", e.kind, e.reason)),
            Some(e) => excepted.push(format!("{repo}: excepted ({}: {}), missing {}", e.kind, e.reason, missing.join("; "))),
            None => red.extend(missing.iter().map(|m| format!("{repo}: {m}"))),
        }
    }
    for e in exceptions {
        if !found.iter().any(|(r, _)| r == &e.repo) {
            red.push(format!("{}: dead exception ({}): no Rust repository of that name was found", e.repo, e.kind));
        }
    }
    (red, excepted)
}

/// What `stack check` and the pre-commit say when a repository has no `assay.conf`: no bench means no test
/// selection and no mutation proof, so a commit there is never proven (2026-12-11: five Rust repositories).
pub const BENCH_MISSING: &str = "assay.conf (the bench: no test selection, no mutation proof; run: assay init)";

/// `stack install`'s visibility: `--public` (every gate, English commits) or `--private`, exactly one of them.
pub fn visibility(args: &[String]) -> Result<bool, String> {
    match (args.iter().any(|a| a == "--public"), args.iter().any(|a| a == "--private")) {
        (true, false) => Ok(true),
        (false, true) => Ok(false),
        _ => Err("REFUSED: say --public or --private (a public project carries every gate and English commits)".into()),
    }
}

/// `stack install`'s build: `--build-own <reason>` (its own script, reason required) or forge.
pub fn install_build(args: &[String]) -> Result<Build, String> {
    match args.iter().position(|a| a == "--build-own") {
        Some(i) => Ok(Build::Own(args.get(i + 1).cloned().filter(|r| !r.trim().is_empty()).ok_or("REFUSED: --build-own needs its reason (which script, and when it moves to forge)")?)),
        None => Ok(Build::Forge),
    }
}

/// `stack install` writes `forge.conf` only for a project forge builds that has none yet (never over one).
pub fn writes_forge_conf(build: &Build, has_forge_conf: bool) -> bool {
    *build == Build::Forge && !has_forge_conf
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-19: the commit no longer waits for its mutation; the publication refuses what it did not prove.
    #[test]
    fn a_publication_needs_a_mutation_proof_of_exactly_its_code() {
        assert_eq!(mutate_paths("name x\nmutate-paths crates/*/src/*.rs\n"), vec!["crates/*/src/*.rs".to_string()]);
        assert!(mutate_paths("name x\n").is_empty());
        let none: &[String] = &[];
        let ok = "t1\nred crates/a/src/lib.rs:3 == => !=\n";
        assert_eq!(mutation_refusal(Some(ok), Some(none)), None, "proven on exactly this code");
        assert!(mutation_refusal(None, Some(none)).unwrap().contains("no mutation proof"));
        assert!(mutation_refusal(Some("\nred x\n"), Some(none)).is_some(), "a proof without its tree proves nothing");
        let blind = mutation_refusal(Some("t1\nred a\nblind crates/a/src/lib.rs:9 x\n"), Some(none)).unwrap();
        assert!(blind.contains("blind crates/a/src/lib.rs:9"), "{blind}");
        assert!(mutation_refusal(Some("t1\nunbuilt crates/a/src/lib.rs:9 x\n"), Some(none)).is_some());
        let moved = mutation_refusal(Some(ok), Some(&["crates/a/src/lib.rs".to_string()])).unwrap();
        assert!(moved.contains("changed since") && moved.contains("crates/a/src/lib.rs"), "{moved}");
        assert!(mutation_refusal(Some(ok), None).unwrap().contains("cannot compare"));
    }

    /// Sabotage (seen blind by assay, 2026-12-11): `build == Build::Forge` swapped, an own build got a forge.conf.
    #[test]
    fn forge_conf_is_written_once_and_only_for_a_forge_build() {
        assert!(writes_forge_conf(&Build::Forge, false));
        assert!(!writes_forge_conf(&Build::Forge, true), "never over an existing one");
        assert!(!writes_forge_conf(&Build::Own("make.sh".into()), false), "its own script builds it");
    }

    /// Sabotage (seen blind by assay, 2026-12-11): `a == "--build-own"` swapped, an own build read as forge.
    #[test]
    fn install_builds_by_forge_unless_its_own_script_says_why() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(install_build(&a(&["--private"])), Ok(Build::Forge));
        assert_eq!(install_build(&a(&["--private", "--build-own", "make.sh until forge"])), Ok(Build::Own("make.sh until forge".into())));
        assert!(install_build(&a(&["--build-own", " "])).is_err());
        assert!(install_build(&a(&["--build-own"])).is_err());
    }

    /// Sabotage (seen blind by assay, 2026-12-11): `a == "--public"` swapped, `--public` read as private.
    #[test]
    fn install_says_public_or_private_never_both_nor_none() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(visibility(&a(&["--public"])), Ok(true));
        assert_eq!(visibility(&a(&["--build-own", "x", "--private"])), Ok(false));
        assert!(visibility(&a(&["--public", "--private"])).is_err());
        assert!(visibility(&a(&[])).is_err());
    }

    #[test]
    fn fleet_exceptions_are_typed_reasoned_and_unique() {
        let ok = parse_fleet_exceptions("# fleet\n\nguard protection its owner says yes first\n").unwrap();
        assert_eq!(ok, vec![FleetException { repo: "guard".into(), kind: "protection".into(), reason: "its owner says yes first".into() }]);
        assert!(parse_fleet_exceptions("guard later because\n").unwrap_err().contains("not one of"));
        assert!(parse_fleet_exceptions("guard protection\n").unwrap_err().contains("no reason"));
        assert!(parse_fleet_exceptions("a protection x\na protection y\n").unwrap_err().contains("twice"));
    }

    #[test]
    fn the_fleet_is_red_on_a_gap_a_dead_exception_and_an_empty_measure() {
        let ex = |r: &str| FleetException { repo: r.into(), kind: "protection".into(), reason: "why".into() };
        let found = vec![("a".to_string(), vec![]), ("b".to_string(), vec!["stack.conf".to_string()]), ("g".to_string(), vec!["stack.conf".to_string()])];
        let (red, excepted) = fleet_verdict(&found, &[ex("g")]);
        assert_eq!(red, vec!["b: stack.conf".to_string()]);
        assert_eq!(excepted.len(), 1);
        let (red, _) = fleet_verdict(&found, &[ex("a"), ex("gone"), ex("g")]);
        assert!(red.iter().any(|l| l.starts_with("a: dead exception")) && red.iter().any(|l| l.starts_with("gone: dead exception")), "{red:?}");
        assert!(fleet_verdict(&[], &[]).0[0].contains("measured nothing"));
        let twice = vec![("g".to_string(), vec!["x".to_string()]), ("g".to_string(), vec![])];
        assert!(fleet_verdict(&twice, &[ex("g")]).0.iter().any(|l| l.contains("two repositories")));
        assert!(fleet_verdict(&found[..1], &[]).0.is_empty());
    }

    #[test]
    fn base64_matches_the_standard_vectors_and_the_header_form() {
        assert_eq!([base64(b"M"), base64(b"Ma"), base64(b"Man"), base64(b"")], ["TQ==", "TWE=", "TWFu", ""]);
        assert_eq!(basic_auth("t"), "Authorization: Basic eC1hY2Nlc3MtdG9rZW46dA==");
    }

    #[test]
    fn co_author_and_session_lines_are_found_any_case_and_nothing_else() {
        let m = "Add a door\n\nCo-Authored-By: someone <a@b.c>\nmeasured: x\nclaude-SESSION: https://x\nRe-session note: fine";
        assert_eq!(private_trailers(m), vec![3, 5]);
        assert!(private_trailers("Add a door\n\nThe session: kept\n").is_empty());
    }

    #[test]
    fn an_older_stack_line_is_replaced_in_place_never_doubled() {
        let old = "#!/bin/sh\nnode check.js\nstack hook pre-commit || { echo old >&2; exit 1; }\nexit 0\n";
        let new = hook_with_line(Some(old), "pre-commit").unwrap();
        assert_eq!(new.matches("stack hook pre-commit").count(), 1, "{new}");
        assert!(new.contains(&hook_line("pre-commit")) && new.contains("node check.js") && new.ends_with("exit 0\n"), "{new}");
        assert_eq!(hook_with_line(Some(&new), "pre-commit"), None);
        assert!(hook_line("pre-commit").contains("cargo install --git https://github.com/zenonlab/forge stack"));
    }

    const PUBLIC: &str = "visibility public\ngates all\ncommit-language english\nbuild forge\n";

    /// Any gate list: the names come from assay at run time, never from this crate.
    fn known() -> Vec<String> {
        ["english", "email", "heavy-door"].map(String::from).to_vec()
    }

    #[test]
    fn a_public_project_carries_everything_and_nothing_lowers_it() {
        let c = parse(PUBLIC, &known()).unwrap();
        assert!(c.public && gate_args(&c).is_empty(), "every gate: no argument, a later gate applies too");
        let e = parse(&PUBLIC.replace("gates all", "gates all except english # x"), &known()).unwrap_err();
        assert!(e.contains("carries every gate") && e.contains("english"), "{e}");
        assert!(parse(&PUBLIC.replace("commit-language english", "commit-language any"), &known()).unwrap_err().contains("commit-language english"));
    }

    #[test]
    fn a_private_project_names_what_it_skips_with_its_reason() {
        let t = "visibility private\ngates all except english,email\ncommit-language any\nbuild forge\n";
        assert!(parse(t, &known()).unwrap_err().contains("without a reason"));
        let c = parse(&t.replace("email\n", "email # French project\n"), &known()).unwrap();
        assert_eq!(gate_args(&c), vec!["--skip".to_string(), "english,email".to_string()]);
        assert_eq!(c.skipped_reason.as_deref(), Some("French project"));
        assert!(parse(&t.replace("build forge", "build own"), &known()).unwrap_err().contains("needs its reason"));
        assert!(parse(&t.replace("english,email", "mail # x"), &known()).unwrap_err().contains("unknown gate"));
        assert!(parse(&t.replace("english,email", "english,email,heavy-door # x"), &known()).unwrap_err().contains("every gate skipped"));
        assert!(parse(&t.replace("all except english,email", "english,email # x"), &known()).unwrap_err().contains("names what it skips"), "the old carried-list form");
        assert!(parse(&format!("{t}jobs 4\n"), &known()).unwrap_err().contains("unknown key"));
    }

    #[test]
    fn the_gate_list_comes_from_assay_and_an_empty_one_is_refused() {
        assert_eq!(parse_gate_list("english\nheavy-door\n").unwrap(), vec!["english".to_string(), "heavy-door".to_string()]);
        assert!(parse_gate_list("").is_err());
        assert!(parse_gate_list("usage: assay gates [--only a,b]").is_err(), "an old assay answers with its usage");
    }

    #[test]
    fn a_hook_keeps_its_lines_and_gets_the_stack_line_once() {
        let fresh = hook_with_line(None, "pre-commit").unwrap();
        assert!(fresh.starts_with("#!/bin/sh\n") && fresh.contains("stack hook pre-commit ||"));
        assert_eq!(hook_with_line(Some(&fresh), "pre-commit"), None, "idempotent");
        let mine = "#!/bin/sh\nset -eu\nnode check.js\nexit 0\n";
        let merged = hook_with_line(Some(mine), "commit-msg").unwrap();
        let lines: Vec<&str> = merged.lines().collect();
        assert_eq!((lines[2], lines[4]), ("node check.js", "exit 0"), "{merged}");
        assert!(lines[3].starts_with("stack hook commit-msg \"$1\" ||"));
    }

    #[test]
    fn a_commit_message_with_an_accented_letter_is_not_english() {
        assert_eq!(foreign_lines("Fix the lock\n\nr\u{e9}par\u{e9}\n# comment \u{e9}\n".as_bytes()), vec![3]);
        assert!(foreign_lines("Arrows \u{2192} and dashes \u{2014} pass".as_bytes()).is_empty());
    }

    #[test]
    fn a_red_public_ci_blocks_the_next_publication_until_a_message_fixes_it() {
        let red = r#"[{"conclusion":"failure","displayTitle":"Cores through the door","status":"completed"}]"#;
        let r = ci_refusal(red, "Title\n\nBody\n").expect("a red CI blocks");
        assert!(r.contains("failure") && r.contains("Cores through the door") && r.contains("Fixes-CI:"), "{r}");
        assert_eq!(ci_refusal(red, "Title\n\nFixes-CI: door case 8 on Linux\n"), None);
        assert!(ci_refusal(red, "Title\nFixes-CI:\n").is_some(), "an empty Fixes-CI names nothing");
        assert_eq!(ci_refusal(r#"[{"conclusion":"success","displayTitle":"x","status":"completed"}]"#, "T"), None);
        assert_eq!(ci_refusal(r#"[{"conclusion":"","displayTitle":"x","status":"in_progress"}]"#, "T"), None);
        assert_eq!(ci_refusal("[]", "T"), None);
        assert!(ci_refusal(r#"[{"conclusion":"timed_out","displayTitle":"x","status":"completed"}]"#, "T").is_some());
    }

    #[test]
    fn attributes_and_names() {
        assert_eq!(
            attributes_with(Some("*.rs text")).unwrap(),
            "*.rs text\n.githooks/* text eol=lf\n*.rs text eol=lf\n*.md text eol=lf\n*.toml text eol=lf\n"
        );
        assert_eq!(attributes_with(Some(".githooks/* text eol=lf\n")).unwrap(), ".githooks/* text eol=lf\n*.rs text eol=lf\n*.md text eol=lf\n*.toml text eol=lf\n");
        assert_eq!(attributes_with(Some("# x\n.githooks/* text eol=lf\n*.rs text eol=lf\n*.md text eol=lf\n*.toml text eol=lf\n")), None);
        assert_eq!(attributes_missing(Some("*.md text eol=lf")), vec![".githooks/* text eol=lf", "*.rs text eol=lf", "*.toml text eol=lf"]);
        assert_eq!(project_name("ctxroute-rs"), "ctxroute-rs");
        assert_eq!(project_name("Mon Projet"), "mon-projet");
        let c = initial_conf(false, &[("english", 3)], &Build::Forge);
        assert_eq!(parse(&c, &known()).unwrap().skipped, vec!["english".to_string()], "{c}");
        assert!(parse(&initial_conf(true, &[], &Build::Own("x".into())), &known()).is_ok());
        assert!(parse(&initial_conf(false, &[], &Build::Forge), &known()).unwrap().skipped.is_empty());
    }

    /// Libraries optimised in development (2026-12-18): read, declared, refused, and added without losing a line.
    #[test]
    fn build_warnings_are_denied_or_declared() {
        assert_eq!(warnings(None), Warnings::Missing, "no file");
        assert_eq!(warnings(Some("[build]\nwarnings = \"deny\"\n")), Warnings::Denied);
        assert_eq!(warnings(Some("build.warnings = \"deny\"\n")), Warnings::Denied, "dotted, outside every table");
        assert_eq!(warnings(Some("[env]\nwarnings = \"deny\"\n")), Warnings::Missing, "another table");
        assert_eq!(warnings(Some("[build]\nwarnings = \"warn\"\n")), Warnings::Missing, "warn without its reason");
        assert_eq!(warnings(Some("[build]\nwarnings = \"warn\" # warnings-allowed: generated code\n")), Warnings::Declared("generated code".into()));
        assert_eq!(config_with_denied_warnings(None).unwrap(), "[build]\nwarnings = \"deny\"\n");
        assert_eq!(config_with_denied_warnings(Some("[build]\njobs = 4\n[env]\nX = \"1\"")).unwrap(), "[build]\nwarnings = \"deny\"\njobs = 4\n[env]\nX = \"1\"\n");
        assert_eq!(config_with_denied_warnings(Some("[env]\nX = \"1\"")).unwrap(), "[env]\nX = \"1\"\n[build]\nwarnings = \"deny\"\n");
        assert_eq!(config_with_denied_warnings(Some("[build]\nwarnings = \"warn\"\n")), None, "never overwrites: check names it");
        assert_eq!(config_with_denied_warnings(Some("[build]\nwarnings = \"deny\"\n")), None);
    }

    #[test]
    fn dev_libraries_are_optimised_or_declared() {
        let s = "[package]\nname = \"x\"\n";
        assert_eq!(dev_libraries(s), DevLibraries::Missing, "no section");
        assert_eq!(dev_libraries("[profile.dev.package.\"*\"]\ndebug = false\n"), DevLibraries::Missing, "section without opt-level");
        assert_eq!(dev_libraries("[profile.dev.package.\"*\"]\nopt-level = 3\n"), DevLibraries::Optimised);
        assert_eq!(dev_libraries("[profile.dev.package.\"*\"]  # libs\nopt-level = \"s\"\n"), DevLibraries::Optimised);
        assert_eq!(dev_libraries("[profile.dev.package.\"*\"]\nopt-level = 0\n"), DevLibraries::Missing, "0 without its reason");
        assert_eq!(dev_libraries("[profile.dev.package.\"*\"]\nopt-level = 0 # libraries-debug: steps into serde\n"), DevLibraries::Declared("steps into serde".into()));
        assert_eq!(dev_libraries("[profile.dev.package.\"*\"]\nopt-level = 0 # libraries-debug:\n"), DevLibraries::Missing, "empty reason");
        // Another section's opt-level is not the libraries' (a line before any section neither: blind 2026-12-19).
        assert_eq!(dev_libraries("opt-level = 3\n[package]\nname = \"x\"\n"), DevLibraries::Missing, "outside every section");
        assert_eq!(dev_libraries("[profile.dev]\nopt-level = 3\n[profile.dev.package.\"*\"]\ndebug = false\n"), DevLibraries::Missing);
        assert_eq!(dev_libraries("[profile.dev.package.\"*\"]\ndebug = false\n[profile.release]\nopt-level = 3\n"), DevLibraries::Missing);
        // Added: appended, or inserted under an existing section, every other line kept.
        let added = manifest_with_dev_libraries(s).unwrap();
        assert!(added.starts_with(s) && dev_libraries(&added) == DevLibraries::Optimised, "{added}");
        let sec = "[profile.dev.package.\"*\"]\ndebug = false\n[profile.release]\nlto = true\n";
        assert_eq!(manifest_with_dev_libraries(sec).unwrap(), "[profile.dev.package.\"*\"]\nopt-level = 3\ndebug = false\n[profile.release]\nlto = true\n");
        assert_eq!(manifest_with_dev_libraries("[profile.dev.package.\"*\"]\nopt-level = 3\n"), None);
        assert_eq!(manifest_with_dev_libraries("[profile.dev.package.\"*\"]\nopt-level = 0\n"), None, "never overwrites a 0: check names it");
    }

    #[test]
    fn a_git_pin_is_stale_when_the_lock_builds_another_commit() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let lock = |r: &str, c: &str| format!("[[package]]\nname = \"x\"\nsource = \"git+https://h/o/x?rev={r}#{c}\"\n[[package]]\nname = \"y\"\nsource = \"git+https://h/o/x?rev={r}#{c}\"\n");
        assert!(stale_git_pins(&lock(&a, &a)).is_empty(), "rev and built commit agree");
        assert_eq!(stale_git_pins(&lock(&a, &b)), vec![format!("https://h/o/x pins rev {a} but Cargo.lock builds {b}")], "one line per pin, never per crate");
        assert!(stale_git_pins(&lock("v1", &b)).is_empty(), "a short rev or a tag resolves to another text by design");
        assert!(stale_git_pins("source = \"registry+https://github.com/rust-lang/crates.io-index\"\n").is_empty());
    }

    #[test]
    fn a_commit_passes_only_with_green_gates_and_no_stale_pin() {
        let stale = vec!["x pins rev a but Cargo.lock builds b".to_string()];
        assert!(pre_commit_passes(true, &[]));
        assert!(!pre_commit_passes(true, &stale), "a stale pin refuses even with green gates");
        assert!(!pre_commit_passes(false, &[]), "red gates refuse even with a clean lock");
    }

    #[test]
    fn a_pin_moves_to_the_published_commit_and_only_its_line_changes() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let m = format!("[workspace.dependencies]\nadmit = {{ git = \"https://h/o/admit\", rev = \"{a}\" }} # pinned\nother = {{ path = \"x\" }}\nadmitx = {{ git = \"https://h/o/x\", rev = \"{a}\" }}\n");
        assert_eq!(git_pin(&m, "admit"), Some((1, "https://h/o/admit".into(), a.clone())));
        assert_eq!(git_pin(&m, "other"), None, "a path dependency is no git pin");
        assert_eq!(git_pin(&m, "nothing"), None);
        let moved = manifest_with_rev(&m, "admit", &b).unwrap();
        assert_eq!(moved, m.replacen(&a, &b, 1), "only the named crate's rev moves, comment and other lines kept");
        assert_eq!(git_pin(&moved, "admitx").unwrap().2, a, "a crate whose name starts the same is untouched");
        assert_eq!(manifest_with_rev(&m, "other", &b), None);
        assert_eq!(published_head(&format!("{b}\tHEAD\n{a}\trefs/heads/main\n")), Some(b.clone()));
        assert_eq!(published_head(&format!("{a}\trefs/heads/main\n")), None, "only HEAD is the published commit");
        assert_eq!(published_head("abc\tHEAD\n"), None, "a short hash is never taken");
        let lock = format!("source = \"git+https://h/o/admit?rev={b}#{b}\"\n");
        assert!(lock_builds(&lock, "https://h/o/admit", &b));
        assert!(!lock_builds(&lock.replace(&format!("#{b}"), &format!("#{a}")), "https://h/o/admit", &b), "a stale commit after # is not built");
    }

    #[test]
    fn a_bump_stops_only_when_the_published_commit_is_pinned_and_built() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        assert!(bump_done(&b, &b, true), "pinned and built: nothing to do");
        assert!(!bump_done(&b, &b, false), "the right rev with a stale lock still moves");
        assert!(!bump_done(&a, &b, true), "an older pin moves");
    }

    #[test]
    fn a_bump_is_kept_only_when_cargo_built_the_published_commit() {
        assert!(bump_holds(true, true));
        assert!(!bump_holds(true, false), "cargo succeeded on another commit: put the manifest back");
        assert!(!bump_holds(false, true), "cargo failed: put the manifest back");
    }
}
