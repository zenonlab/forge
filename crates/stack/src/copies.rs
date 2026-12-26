//! `stack copies [--into <file>] <place> <folder>...` (F35): the commits that exist on this disk only get a second copy.
//! One bare repository per project under `<place>`, brought up to date by git itself: only what is new is written.
//! WARNING: the copy FETCHES; the project never pushes. A push would play the project's own hooks (tests, a private rule) for a
//! local copy, and skipping them would teach everyone to skip them. Nothing leaves the machine.
use super::*;

/// The branches and the tags, moved even when history was rewritten: the copy's own reflog keeps the commits they left.
const ALL_REFS: [&str; 2] = ["+refs/heads/*:refs/heads/*", "+refs/tags/*:refs/tags/*"];

fn told(dir: &Path, args: &[&str]) -> Result<(), String> {
    let o = command("git").arg("-C").arg(dir).args(args).stdin(Stdio::null()).output().map_err(|e| format!("git: {e}"))?;
    if o.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("git said nothing").trim().to_string())
}

fn copy_one(from: &Path, to: &Path) -> Result<(), String> {
    if !to.join("HEAD").is_file() {
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        told(to, &["init", "-q", "--bare"])?;
        told(to, &["config", "core.logAllRefUpdates", "true"])?;
    }
    told(to, &["fetch", "-q", "--update-shallow", "--no-write-fetch-head", &from.to_string_lossy(), ALL_REFS[0], ALL_REFS[1]])?;
    // Read back: a branch git refused is not in its exit code.
    let heads = |dir: &Path| git(dir, &["for-each-ref", "--format=%(objectname) %(refname)", "refs/heads"]).ok_or("git does not list the branches");
    let missing = stack_plan::branches_not_copied(&heads(from)?, &heads(to)?);
    if !missing.is_empty() {
        return Err(format!("not in the copy after git's fetch: {}", missing.join(", ")));
    }
    // The project's own current branch, or a clone of the copy opens on a branch that does not exist: empty.
    match git(from, &["symbolic-ref", "-q", "HEAD"]) {
        Some(branch) => told(to, &["symbolic-ref", "HEAD", branch.trim()]),
        None => Ok(()),
    }
}

pub(crate) fn copies(args: &[String]) -> Result<i32, String> {
    let (into, rest) = flaws::into_of(args)?;
    let (place, folders) = rest.split_first().filter(|(_, f)| !f.is_empty()).ok_or("REFUSED: stack copies [--into <file>] <place> <folder>...")?;
    // A place written for another system (a drive letter read on Linux) would be a folder of the current one.
    if !Path::new(place).is_absolute() {
        return Err(format!("REFUSED: the place of the copies is no absolute path here: {place}"));
    }
    visiting(&std::env::current_dir().map_err(|e| e.to_string())?)?;
    let dirs: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
    let (repos, others) = repositories(&dirs)?;
    let alone = |p: &Path| git(p, &["rev-list", "--count", "--branches", "--not", "--remotes"]).map(|s| s.trim().to_string());
    let found: Vec<(Repo, Option<String>)> = repos.into_iter().chain(others).filter(|(_, p)| p.join(".git").is_dir()).map(|r| (alone(&r.1), r)).map(|(n, r)| (r, n)).collect();
    let (owed, mut reds) = stack_plan::copies_owed(&found.iter().map(|((n, _), c)| (n.as_str(), c.as_deref())).collect::<Vec<_>>());
    for i in &owed {
        let (name, from) = &found[*i].0;
        let to = Path::new(place).join(format!("{name}.git"));
        match copy_one(from, &to) {
            Err(e) => reds.push(format!("{name}: its commits exist on this disk only, not copied to {place} ({e})")),
            Ok(()) if forge_os::same_volume(from, &to) => reds.push(format!("{name}: copied, but on the same disk as the project: one lost disk takes both")),
            Ok(()) => {}
        }
    }
    flaws::keep(into.as_deref(), &reds)?;
    for r in &reds {
        say(&format!("NO SECOND COPY: {r}"));
    }
    say(&format!("{} repositories hold commits that exist nowhere else, {} not safe", owed.len(), reds.len()));
    Ok(i32::from(!reds.is_empty()))
}
