//! `stack release`: which projects move, in which order, and the one step each still owes. Pure decisions: the facts are
//! measured by `stack`, again after every step, so a release cut anywhere is resumed by the same command.
use std::collections::{HashMap, HashSet};

/// One project of the machine: where it is published (`None` = private) and the git urls its manifest pins.
pub struct Project {
    pub url: Option<String>,
    pub pins: Vec<String>,
}

/// Two spellings of one repository are one url (`.git`, a trailing `/`).
pub fn same_url(a: &str, b: &str) -> bool {
    bare(a) == bare(b)
}

fn bare(url: &str) -> &str {
    let u = url.trim_end_matches('/');
    u.strip_suffix(".git").unwrap_or(u)
}

/// Every crate a manifest pins by `git` + `rev`, with its url.
pub fn git_pins(manifest: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in manifest.lines() {
        let name = l.split_once('=').map(|(n, _)| n.trim()).unwrap_or("");
        if let Some((_, url, _)) = crate::git_pin(l, name) {
            if !out.contains(&(name.to_string(), url.clone())) {
                out.push((name.to_string(), url));
            }
        }
    }
    out
}

/// A commit is pinned in ONE place, the root manifest: `stack bump` and `stack release` read no other, so a pin written
/// in a member was moved by nobody (2027-01-01: two projects built on two versions of the memory door). One line for
/// each pin met in another manifest; `manifests` = every tracked one, (path, text).
pub fn pins_outside_root(manifests: &[(String, String)], root: &str) -> Vec<String> {
    let elsewhere = manifests.iter().filter(|(path, _)| path != root);
    elsewhere.flat_map(|(path, text)| git_pins(text).into_iter().map(move |(k, _)| format!("{path} pins {k} itself: pin it in `[workspace.dependencies]` of {root}, and write `{k}.workspace = true` here"))).collect()
}

/// The projects a release of `start` moves, each after everything it pins; `start` first. A cycle is refused by name:
/// no order would leave every project built on published code.
pub fn release_order(projects: &[Project], start: usize) -> Result<Vec<usize>, String> {
    let mut users: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, p) in projects.iter().enumerate() {
        for u in p.pins.iter().map(|u| bare(u)).collect::<HashSet<_>>() {
            users.entry(u).or_default().push(i);
        }
    }
    let next = |i: usize| projects[i].url.as_deref().and_then(|u| users.get(bare(u))).cloned().unwrap_or_default();
    let mut waits: HashMap<usize, usize> = HashMap::from([(start, 0)]);
    let mut seen = vec![start];
    while let Some(i) = seen.pop() {
        for d in next(i) {
            if !waits.contains_key(&d) {
                seen.push(d);
            }
            *waits.entry(d).or_insert(0) += 1;
        }
    }
    let (mut order, mut ready) = (Vec::new(), if waits[&start] == 0 { vec![start] } else { Vec::new() });
    while let Some(i) = ready.pop() {
        order.push(i);
        for d in next(i) {
            let left = waits.entry(d).or_insert(1);
            *left -= 1;
            if *left == 0 {
                ready.push(d);
            }
        }
    }
    if order.len() == waits.len() { Ok(order) } else { Err("REFUSED: these projects pin each other in a circle: no order publishes them".into()) }
}

/// What is true of one project now. A fact not measured yet is false: its step then does nothing twice.
#[derive(Clone, Copy, Default)]
pub struct Facts {
    /// Every pin on a released project is, and is built at, its published commit.
    pub current: bool,
    /// Every test of HEAD has a green that still holds (`assay proven`).
    pub proven: bool,
    /// The mutation proof covers HEAD's code.
    pub mutated: bool,
    /// The public main is HEAD's tree (a private project publishes nothing: true).
    pub published: bool,
    /// Each of its programs installed on this machine is byte for byte its release build.
    pub installed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Move,
    Prove,
    Mutate,
    Publish,
    Install,
}

/// The next step a project owes; `None` = released. WARNING: never publish before both proofs, never install what is
/// not published: an installed program nobody else can obtain is the drift this command ends.
pub fn next_step(f: &Facts) -> Option<Step> {
    let owed = [(f.current, Step::Move), (f.proven, Step::Prove), (f.mutated, Step::Mutate), (f.published, Step::Publish), (f.installed, Step::Install)];
    owed.into_iter().find(|(met, _)| !met).map(|(_, s)| s)
}

/// The step to play, refused when it was already played here and its fact is still false: a loop is never an answer.
pub fn step_to_play(f: &Facts, played: &[Step]) -> Result<Option<Step>, String> {
    match next_step(f) {
        Some(s) if played.contains(&s) => Err(format!("REFUSED: {s:?} was played and what it owed is still missing (read above)")),
        s => Ok(s),
    }
}

/// Does everything between the public main and HEAD come from moving a pin? Then the message is written by the release;
/// otherwise the project holds work of its own, and only its author can say what it is.
pub fn pure_move(project: &str, changed: &[String]) -> Result<(), String> {
    match changed.iter().all(|p| ["Cargo.toml", "Cargo.lock"].contains(&p.rsplit('/').next().unwrap_or(p))) {
        true => Ok(()),
        false => Err(format!("REFUSED: {project} holds unpublished work of its own: say it with --for {project}=<message file>")),
    }
}

/// Is everything committed? `status` = `git status --porcelain`; one git could not give is refused, never read as clean.
pub fn all_committed(status: Option<&str>, refusal: &str) -> Result<(), String> {
    if status == Some("") { Ok(()) } else { Err(format!("REFUSED: {refusal}")) }
}

/// The message of a commit that only moves pins: `moved` = (crate, published commit).
pub fn move_message(moved: &[(String, String)]) -> String {
    let short = |c: &str| c.chars().take(12).collect::<String>();
    let list: Vec<String> = moved.iter().map(|(k, c)| format!("{k} {}", short(c))).collect();
    format!("Build on the published {}\n\nThe pin and the lock moved together, written by cargo; nothing else changed.\n", list.join(", "))
}

/// The programs a workspace builds, out of `cargo metadata --no-deps`.
pub fn programs(metadata: &str) -> Vec<String> {
    metadata.split("\"kind\":[\"bin\"]").skip(1).filter_map(|r| r.split("\"name\":\"").nth(1)?.split('"').next().map(String::from)).collect()
}

/// `stack release <message file> [--plan] [--for <project>=<message file>]... <folder>...`
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReleaseArgs {
    pub plan: bool,
    pub message: Option<String>,
    pub messages: Vec<(String, String)>,
    pub folders: Vec<String>,
}

impl ReleaseArgs {
    /// The message file of `project`: the one given for it by name, else the release's own for the project released.
    pub fn message_of(&self, project: &str, released: bool) -> Option<&str> {
        let named = self.messages.iter().find(|(p, _)| p == project).map(|(_, f)| f.as_str());
        named.or(self.message.as_deref().filter(|_| released))
    }
}

/// A program that did not end green stops the release with `refusal`; one that could not start (`None`) too.
pub fn ended_green(code: Option<i32>, refusal: &str) -> Result<(), String> {
    if code == Some(0) { Ok(()) } else { Err(format!("REFUSED: {refusal}")) }
}

pub fn release_args(args: &[String]) -> Result<ReleaseArgs, String> {
    let mut out = ReleaseArgs::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--plan" => out.plan = true,
            "--for" => {
                let (p, f) = it.next().and_then(|v| v.split_once('=')).ok_or("REFUSED: --for takes <project>=<message file>")?;
                out.messages.push((p.into(), f.into()));
            }
            v if v.starts_with("--") => return Err(format!("REFUSED: unknown option {v}")),
            v if out.message.is_none() => out.message = Some(v.into()),
            v => out.folders.push(v.into()),
        }
    }
    if out.folders.is_empty() {
        return Err("REFUSED: give the public message file, then the folders holding the projects (stack release <message file> <folder>...)".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(url: &str, pins: &[&str]) -> Project {
        Project { url: Some(url).filter(|u| !u.is_empty()).map(String::from), pins: pins.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn a_release_moves_every_user_after_all_it_pins() {
        // 0 door; 1 private user of both; 2 compiler pins door; 3 unrelated.
        let p = [project("https://h/door.git", &[]), project("", &["https://h/door", "https://h/compiler"]), project("https://h/compiler", &["https://h/door"]), project("https://h/x", &["https://h/y"])];
        assert_eq!(release_order(&p, 0).unwrap(), vec![0, 2, 1]);
        assert_eq!(release_order(&p, 2).unwrap(), vec![2, 1]);
        assert_eq!(release_order(&p, 1).unwrap(), vec![1], "a private project has no user");
        let ring = [project("https://h/a", &["https://h/b"]), project("https://h/b", &["https://h/a"])];
        assert!(release_order(&ring, 0).unwrap_err().contains("circle"));
    }

    #[test]
    fn two_spellings_of_a_repository_are_one() {
        assert!(same_url("https://h/o/a.git", "https://h/o/a/"));
        assert!(!same_url("https://h/o/a", "https://h/o/ab"));
    }

    #[test]
    fn every_git_pin_of_a_manifest_is_read_once() {
        let r = "a".repeat(40);
        let m = format!("[workspace.dependencies]\nadmit = {{ git = \"https://h/admit\", rev = \"{r}\" }}\nlocal = {{ path = \"x\" }}\n# old = {{ git = \"https://h/old\", rev = \"{r}\" }}\n[dev-dependencies]\nadmit = {{ git = \"https://h/admit\", rev = \"{r}\" }}\n");
        assert_eq!(git_pins(&m), vec![("admit".to_string(), "https://h/admit".to_string())]);
    }

    /// Sabotages: the root's own pin accused; a member's pin let through; a member that follows the root accused.
    #[test]
    fn a_commit_is_pinned_in_the_root_manifest_only() {
        let pin = format!("[dependencies]\nadmit = {{ git = \"https://h/admit\", rev = \"{}\" }}\n", "a".repeat(40));
        let at = |path: &str, text: &str| (path.to_string(), text.to_string());
        let met = [at("Cargo.toml", &pin), at("crates/a/Cargo.toml", "[dependencies]\nadmit.workspace = true\n"), at("crates/b/Cargo.toml", &pin)];
        let said = pins_outside_root(&met, "Cargo.toml");
        assert!(said.len() == 1 && said[0].starts_with("crates/b/Cargo.toml pins admit itself"), "{said:?}");
        assert!(pins_outside_root(&met[..2], "Cargo.toml").is_empty());
    }

    /// Sabotage: any step skipped or swapped.
    #[test]
    fn a_project_owes_its_steps_in_one_order_and_none_is_skipped() {
        let mut f = Facts::default();
        let mut owed = Vec::new();
        while let Some(s) = next_step(&f) {
            owed.push(s);
            match s {
                Step::Move => f.current = true,
                Step::Prove => f.proven = true,
                Step::Mutate => f.mutated = true,
                Step::Publish => f.published = true,
                Step::Install => f.installed = true,
            }
        }
        assert_eq!(owed, vec![Step::Move, Step::Prove, Step::Mutate, Step::Publish, Step::Install]);
        assert_eq!(next_step(&Facts { proven: false, ..f }), Some(Step::Prove), "a published project whose test is red is proven again");
    }

    #[test]
    fn a_step_that_changed_nothing_is_never_played_twice() {
        let f = Facts { current: true, ..Default::default() };
        assert_eq!(step_to_play(&f, &[Step::Move]), Ok(Some(Step::Prove)));
        assert!(step_to_play(&f, &[Step::Move, Step::Prove]).unwrap_err().contains("Prove was played"));
    }

    #[test]
    fn a_release_writes_the_message_only_of_a_pure_move() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pure_move("forge", &v(&["Cargo.toml", "shell/Cargo.lock"])), Ok(()));
        assert!(pure_move("forge", &v(&["Cargo.lock", "crates/a/src/lib.rs"])).unwrap_err().contains("--for forge="));
        let m = move_message(&[("admit".into(), "38fb3d0aaaaabbbb".into())]);
        assert!(m.starts_with("Build on the published admit 38fb3d0aaaaa\n\n"), "{m}");
    }

    #[test]
    fn the_programs_of_a_workspace_are_read_and_its_libraries_left() {
        let m = r#"{"targets":[{"kind":["lib"],"crate_types":["lib"],"name":"plan"},{"kind":["bin"],"crate_types":["bin"],"name":"stack"}]},{"targets":[{"kind":["bin"],"crate_types":["bin"],"name":"forge"},{"kind":["test"],"name":"door"}]}"#;
        assert_eq!(programs(m), vec!["stack", "forge"]);
    }

    #[test]
    fn a_projects_message_is_its_own_and_the_release_message_is_never_lent() {
        let a = ReleaseArgs { message: Some("m".into()), messages: vec![("forge".into(), "f".into())], ..Default::default() };
        assert_eq!([a.message_of("admit", true), a.message_of("forge", false), a.message_of("other", false)], [Some("m"), Some("f"), None]);
        assert_eq!(a.message_of("forge", true), Some("f"), "a message given by name wins");
    }

    #[test]
    fn a_status_git_could_not_give_is_never_a_clean_one() {
        assert_eq!(all_committed(Some(""), "x"), Ok(()));
        assert_eq!(all_committed(Some(" M a.rs"), "commit first"), Err("REFUSED: commit first".into()));
        assert!(all_committed(None, "x").is_err());
    }

    #[test]
    fn only_a_green_end_lets_a_release_go_on() {
        assert_eq!(ended_green(Some(0), "x"), Ok(()));
        assert_eq!(ended_green(Some(4), "forge was not installed"), Err("REFUSED: forge was not installed".into()));
        assert!(ended_green(None, "x").is_err(), "a program that never started proved nothing");
    }

    #[test]
    fn a_release_names_its_message_and_its_folders() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = release_args(&v(&["m.txt", "--for", "forge=f.txt", "--plan", "work", "apps"])).unwrap();
        assert_eq!(a, ReleaseArgs { plan: true, message: Some("m.txt".into()), messages: vec![("forge".into(), "f.txt".into())], folders: v(&["work", "apps"]) });
        assert!(release_args(&v(&["m.txt"])).unwrap_err().contains("folders"));
        assert!(release_args(&v(&["m.txt", "--for", "forge", "work"])).unwrap_err().contains("--for"));
        assert!(release_args(&v(&["--fast", "m.txt", "work"])).unwrap_err().contains("--fast"));
    }
}
