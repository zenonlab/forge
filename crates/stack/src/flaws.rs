//! `stack flaws`: the known flaws of every third-party library, asked to `cargo-deny` (the RustSec base), never judged
//! here (F33; decisions in `stack_plan::flaws`). Three callers: by hand, `stack publish`, and the fleet's daily look.

use super::*;
use std::io::Read;
use std::time::Duration;

/// DECLARED time: `cargo-deny` reads the network (the base of advisories), which nobody here can answer for. Over it the
/// project is « not judged », a red, never a green.
const ANSWER_LIMIT: Duration = Duration::from_secs(120);

/// The known flaws of the libraries of every lock git tracks in `root` (prototypes and tools too: no list of folders).
pub(crate) fn flaws_at(root: &Path) -> Vec<String> {
    let locks = git(root, &["ls-files", "--", "*Cargo.lock"]).map(|s| stack_plan::named_lines(&s)).unwrap_or_default();
    if locks.is_empty() {
        return vec!["known flaws not judged (git tracks no Cargo.lock here)".into()];
    }
    let of = |lock: &String| {
        let dir = lock.strip_suffix("Cargo.lock").unwrap_or(lock).trim_end_matches('/').to_string();
        let found = match ask(&root.join(&dir)) {
            Ok((code, said)) => stack_plan::flaws(code, &said),
            Err(e) => vec![format!("known flaws not judged ({e})")],
        };
        found.into_iter().map(move |f| if dir.is_empty() { f } else { format!("{dir}: {f}") }).collect::<Vec<_>>()
    };
    locks.iter().flat_map(of).collect()
}

/// `cargo-deny`'s exit code and words in `dir`, within `ANSWER_LIMIT`.
fn ask(dir: &Path) -> Result<(Option<i32>, String), String> {
    let mut c = command("cargo-deny");
    c.args(stack_plan::ASK).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("cargo-deny not on PATH, {e}: cargo install --locked cargo-deny"))?;
    let mut words = child.stderr.take().ok_or("no stderr")?;
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = words.read_to_end(&mut said);
        let _ = tell.send(String::from_utf8_lossy(&said).into_owned());
    });
    let said = told.recv_timeout(ANSWER_LIMIT).map_err(|_| {
        let _ = child.kill();
        format!("cargo-deny said nothing in {} s", ANSWER_LIMIT.as_secs())
    });
    let code = child.wait().map_err(|e| e.to_string())?.code();
    said.map(|s| (code, s))
}

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `--into <file>` first, or nothing; then the rest of the words.
pub(crate) fn into_of(args: &[String]) -> Result<(Option<PathBuf>, &[String]), String> {
    match args.split_first() {
        Some((a, rest)) if a == "--into" => rest.split_first().map(|(f, r)| (Some(PathBuf::from(f)), r)).ok_or("REFUSED: --into needs its file".into()),
        _ => Ok((None, args)),
    }
}

/// Keeps a look's answer for the fleet, written aside then renamed: a session that reads meanwhile sees one whole answer.
pub(crate) fn keep(into: Option<&Path>, reds: &[String]) -> Result<(), String> {
    let Some(file) = into else { return Ok(()) };
    let aside = file.with_extension(format!("{}.new", std::process::id()));
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("REFUSED: {} ({e})", d.display()))?;
    }
    std::fs::write(&aside, stack_plan::look_text(now_s(), reds)).and_then(|()| std::fs::rename(&aside, file)).map_err(|e| format!("REFUSED: {} unwritable ({e})", file.display()))
}

/// `stack flaws [--into <file>] [<folder>...]`: this repository, or every Rust repository under the folders. `--into`
/// keeps the answer for `stack fleet --flaws <file>`. A linked worktree is the repository it comes from: not asked twice.
pub(crate) fn flaws(args: &[String]) -> Result<i32, String> {
    let (into, folders) = into_of(args)?;
    let reds: Vec<String> = if folders.is_empty() {
        flaws_at(&repo_root()?)
    } else {
        visiting(&std::env::current_dir().map_err(|e| e.to_string())?)?;
        let dirs: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
        let (repos, _) = repositories(&dirs)?;
        repos.iter().filter(|(_, p)| p.join(".git").is_dir()).flat_map(|(n, p)| flaws_at(p).into_iter().map(move |f| format!("{n}: {f}"))).collect()
    };
    keep(into.as_deref(), &reds)?;
    for r in &reds {
        say(&format!("KNOWN FLAW: {r}"));
    }
    if reds.is_empty() {
        say("no known flaw in any library");
    }
    Ok(i32::from(!reds.is_empty()))
}

/// What the fleet says of the last look at `what` kept in `file` by `stack <verb> --into <file> [<place>] <folder>...`; a look that is due starts apart, never waited for (a session
/// start reads no network), and the next session reads it.
pub(crate) fn last_look(verb: &str, what: &str, file: &str, place: Option<&String>, dirs: &[PathBuf]) -> Vec<String> {
    let kept = std::fs::read_to_string(file).ok();
    let mut gaps = stack_plan::look_gaps(kept.as_deref(), now_s(), what);
    if stack_plan::look_due(kept.as_deref(), now_s()) {
        let words = forge_os::own_exe().map_err(|e| e.to_string()).map(|me| {
            let mut w = vec![me.to_string_lossy().into_owned(), verb.into(), "--into".into(), file.to_string()];
            w.extend(place.cloned());
            w.extend(dirs.iter().map(|d| d.to_string_lossy().into_owned()));
            w
        });
        if let Err(e) = words.and_then(|w| forge_os::start_apart(&w)) {
            gaps.push(format!("{what}: the look did not start ({e})"));
        }
    }
    gaps
}
