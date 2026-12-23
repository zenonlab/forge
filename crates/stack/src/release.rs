//! `stack release`: one published project carried through every project of the machine that pins it: pin moved and
//! committed, proven, mutated, published, built and installed. Facts are measured here, decided in `stack_plan`.
use super::*;
use stack_plan::{Facts, Step};

/// One project met under the folders.
struct Met {
    name: String,
    root: PathBuf,
    manifest: PathBuf,
}

/// What one release knows from start to end.
struct Release {
    args: stack_plan::ReleaseArgs,
    /// Where this machine's programs live: the folder of this one, read before any of them is replaced.
    programs: PathBuf,
    /// The urls whose published commit the later projects must build on.
    moved: Vec<String>,
}

fn shown(root: &Path, program: &str, args: &[&str]) -> Option<i32> {
    command(program).args(args).current_dir(root).stdin(Stdio::null()).status().ok()?.code()
}

fn read(root: &Path, program: &str, args: &[&str]) -> Option<String> {
    let o = command(program).args(args).current_dir(root).stdin(Stdio::null()).stderr(Stdio::inherit()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn publish_url(root: &Path) -> Option<String> {
    git(root, &["config", "stack.publishUrl"]).filter(|s| !s.is_empty())
}

/// The Rust repositories directly under the folders. A linked worktree (its `.git` is a file) is a bench's copy.
fn met(folders: &[String]) -> Result<Vec<Met>, String> {
    let mut out = Vec::new();
    for f in folders {
        let inside = std::fs::read_dir(f).map_err(|e| format!("REFUSED: {f} unreadable ({e})"))?;
        let mut roots: Vec<PathBuf> = inside.flatten().map(|e| e.path()).filter(|p| p.join(".git").is_dir()).collect();
        roots.sort();
        out.extend(roots.into_iter().filter_map(|root| Some(Met { name: root.file_name()?.to_string_lossy().into_owned(), manifest: root_manifest(&root)?, root })));
    }
    Ok(out)
}

/// The public main of `url`, fetched into `root` (a public repository is read without a token).
fn public_main(root: &Path, url: &str) -> Option<String> {
    git(root, &["fetch", "-q", url, "main"])?;
    git(root, &["rev-parse", "FETCH_HEAD"])
}

/// `m` for this release alone, until the value is dropped or this program dies (kernel lock). Two releases at once
/// put back each other's pins and replaced each other's proof (paid 2026-12-23): the second is refused by name.
fn alone(m: &Met) -> Result<std::fs::File, String> {
    let path = m.root.join(".git").join("stack-release.lock");
    let refused = |e: std::io::Error| format!("REFUSED: {}: {e}", path.display());
    let f = std::fs::File::options().create(true).truncate(false).write(true).open(&path).map_err(refused)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!("REFUSED: another `stack release` is at work on {}; it does everything this one would", m.name)),
        Err(std::fs::TryLockError::Error(e)) => Err(refused(e)),
    }
}

impl Release {
    /// The crates of `m` that a released project publishes.
    fn pins(&self, m: &Met) -> Vec<String> {
        let text = std::fs::read_to_string(&m.manifest).unwrap_or_default();
        stack_plan::git_pins(&text).into_iter().filter(|(_, u)| self.moved.iter().any(|d| stack_plan::same_url(u, d))).map(|(k, _)| k).collect()
    }

    /// The facts of `m`, cheapest first: what comes after the first false one is not measured.
    fn facts(&self, m: &Met) -> Result<Facts, String> {
        let mut f = Facts { current: true, ..Default::default() };
        for k in self.pins(m) {
            f.current &= pin_state(&m.manifest, &k)?.current();
        }
        let same_tree = |url: &String| public_main(&m.root, url).and_then(|p| git(&m.root, &["rev-parse", &format!("{p}^{{tree}}")])).is_some_and(|t| Some(t) == git(&m.root, &["rev-parse", "HEAD^{tree}"]));
        let public = publish_url(&m.root);
        f.published = public.as_ref().is_none_or(same_tree);
        // A public tree went through both proofs to get there (`publish_at`).
        let vouched = public.is_some() && f.published;
        f.proven = vouched || f.current && proof_gap(&m.root).is_none();
        f.mutated = vouched || f.proven && mutation_gap(&m.root).is_none();
        f.installed = !self.args.plan && f.current && f.mutated && f.published && self.stale_programs(m)?.is_empty();
        Ok(f)
    }

    /// The programs of `m` installed on this machine that are not its release build, built first.
    fn stale_programs(&self, m: &Met) -> Result<Vec<String>, String> {
        let here = |n: &String| self.programs.join(format!("{n}{}", std::env::consts::EXE_SUFFIX));
        let dir = m.manifest.parent().unwrap_or(&m.root);
        let all = read(dir, "cargo", &["metadata", "--no-deps", "--format-version", "1"]).ok_or("REFUSED: cargo metadata failed")?;
        let mine: Vec<String> = stack_plan::programs(&all).into_iter().filter(|n| here(n).is_file()).collect();
        if mine.is_empty() {
            return Ok(mine);
        }
        stack_plan::ended_green(shown(&m.root, "forge", &["build", "--release", "-q"]), &format!("the release build of {} failed", m.name))?;
        let built = PathBuf::from(read(&m.root, "forge", &["--print-target"]).ok_or("REFUSED: forge names no build folder")?).join("release");
        let bytes = |p: PathBuf| std::fs::read(p).ok();
        Ok(mine.into_iter().filter(|n| bytes(here(n)) != bytes(built.join(format!("{n}{}", std::env::consts::EXE_SUFFIX)))).collect())
    }

    /// Moves every pin of `m` then commits, or leaves the project exactly as it was.
    fn move_pins(&self, m: &Met) -> Result<(), String> {
        let files = [m.manifest.clone(), m.manifest.with_file_name("Cargo.lock")];
        let before: Vec<Option<Vec<u8>>> = files.iter().map(|p| std::fs::read(p).ok()).collect();
        let done = self.move_and_commit(m, &files);
        if done.is_err() {
            for (p, b) in files.iter().zip(before) {
                let _ = b.map(|b| std::fs::write(p, b));
            }
            let _ = git(&m.root, &["reset", "-q"]);
        }
        done
    }

    fn move_and_commit(&self, m: &Met, files: &[PathBuf]) -> Result<(), String> {
        let mut moved = Vec::new();
        for k in self.pins(m) {
            bump_at(&m.root, &k)?;
            moved.push((k.clone(), pin_state(&m.manifest, &k)?.published));
        }
        let names: Vec<String> = files.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let message = stack_plan::move_message(&moved);
        git(&m.root, &["add", "--", &names[0], &names[1]]).ok_or("REFUSED: git add failed")?;
        stack_plan::ended_green(shown(&m.root, "git", &["commit", "-q", "-m", message.trim_end()]), &format!("the commit of {} was refused (read above); its pins are put back", m.name))
    }

    /// The public message of `m`: its own file, else the one of a pure move.
    fn message(&self, m: &Met, first: bool) -> Result<String, String> {
        if let Some(f) = self.args.message_of(&m.name, first) {
            return std::fs::read_to_string(f).map_err(|e| format!("REFUSED: {f} unreadable ({e})"));
        }
        let url = publish_url(&m.root).unwrap_or_default();
        let main = public_main(&m.root, &url).ok_or_else(|| format!("REFUSED: the public main of {} is unreadable", m.name))?;
        let changed: Vec<String> = git(&m.root, &["diff", "--name-only", &main, "HEAD"]).unwrap_or_default().lines().map(String::from).collect();
        stack_plan::pure_move(&m.name, &changed)?;
        let pins = self.pins(m).into_iter().map(|k| pin_state(&m.manifest, &k).map(|s| (k, s.published)));
        Ok(stack_plan::move_message(&pins.collect::<Result<Vec<_>, _>>()?))
    }

    fn play(&self, m: &Met, step: Step, first: bool) -> Result<(), String> {
        // A detached run of this project ends first: a new one would replace it.
        let bench = |args: &[&str]| {
            let _ = shown(&m.root, "assay", &["wait", "3600"]);
            let _ = shown(&m.root, "assay", args);
            let _ = shown(&m.root, "assay", &["wait", "3600"]);
        };
        match step {
            Step::Move => self.move_pins(m)?,
            Step::Prove => bench(&["start"]),
            Step::Mutate => bench(&["start", "--mutate", "auto"]),
            Step::Publish => publish_at(&m.root, &self.message(m, first)?)?,
            Step::Install => {
                let folder = self.programs.to_string_lossy().into_owned();
                for p in self.stale_programs(m)? {
                    stack_plan::ended_green(shown(&m.root, "forge", &["--install", &p, &folder]), &format!("{p} was not installed (read above)"))?;
                }
            }
        }
        Ok(())
    }

    /// Everything `m` still owes, one step at a time, its facts measured again after each.
    fn carry(&self, m: &Met, first: bool) -> Result<(), String> {
        let _alone = alone(m)?;
        stack_plan::all_committed(git(&m.root, &["status", "--porcelain"]).as_deref(), &format!("{} holds uncommitted changes: commit them, then run the same command", m.name))?;
        let mut played = Vec::new();
        while let Some(step) = stack_plan::step_to_play(&self.facts(m)?, &played).map_err(|e| format!("{}: {e}", m.name))? {
            say(&format!("{}: {step:?}", m.name));
            self.play(m, step, first)?;
            played.push(step);
        }
        say(&format!("{}: released", m.name));
        Ok(())
    }
}

/// `stack release <message file> [--plan] [--for <project>=<message file>]... <folder>...`, from the project released.
pub(crate) fn release(args: &[String]) -> Result<i32, String> {
    let args = stack_plan::release_args(args)?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let programs = me.parent().ok_or("REFUSED: this program has no folder")?.to_path_buf();
    let root = repo_root()?;
    visiting(&root)?;
    let all = met(&args.folders)?;
    let same = |p: &Path| std::fs::canonicalize(p).ok();
    let start = all.iter().position(|m| same(&m.root) == same(&root)).ok_or("REFUSED: the project released is not under the folders given")?;
    let projects: Vec<stack_plan::Project> = all.iter().map(|m| stack_plan::Project { url: publish_url(&m.root), pins: stack_plan::git_pins(&std::fs::read_to_string(&m.manifest).unwrap_or_default()).into_iter().map(|(_, u)| u).collect() }).collect();
    let order = stack_plan::release_order(&projects, start)?;
    let mut r = Release { args, programs, moved: Vec::new() };
    for i in order {
        let m = &all[i];
        if r.args.plan {
            println!("{}: {}", m.name, stack_plan::next_step(&r.facts(m)?).map(|s| format!("{s:?}")).unwrap_or_default());
        } else {
            r.carry(m, r.moved.is_empty())?;
        }
        r.moved.extend(projects[i].url.clone());
    }
    Ok(0)
}
