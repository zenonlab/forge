//! Settings of one build: the machine file (`forge-machine.conf`: where builds live on THIS machine), then the
//! project's `forge.conf` (at its root: what it builds), the project winning on a repeated key.
//! Format, no library: `<key> <value>` per line, `#` starts a comment.
//! WARNING: every key is REQUIRED and the list is CLOSED: a missing, unknown, repeated or malformed key is a
//! NAMED REFUSAL, never a default (a value invented by forge would silently change what the project's owner
//! wrote). Optional features say so explicitly with `none`.
//! Any key can be overridden for one run by the environment: `FORGE_<KEY>` (upper case, `-` becomes `_`),
//! e.g. `FORGE_TARGET`, so a caller never edits the file for a one-off.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

/// Every key forge reads, in the order a project file is written.
pub const KEYS: &[&str] = &["name", "workdir", "target", "temp", "lock", "budget-s", "floor-disk-mb", "floor-commit-mb", "ceiling-mb", "cache", "evict-root", "runner", "make-room", "bring-drive", "linux", "ceiling-exit", "ram-target", "priority", "needs", "park", "park-max-mb"];

/// The keys no value fits every machine (paths, lock, floors, budget, rank) or that a project names: a file
/// that lacks one is REFUSED by name, never completed. ⚠️ Every key of `KEYS` is in EXACTLY one of `REQUIRED`
/// and `OFF` (test `every_key_is_required_or_has_an_off_value`): a new key cannot be added without choosing.
pub const REQUIRED: &[&str] = &["name", "workdir", "target", "temp", "lock", "budget-s", "floor-disk-mb", "floor-commit-mb", "priority"];

/// Keys forge no longer reads, each with who answers instead: `fill_machine` takes their line out, any other read
/// refuses them by that name. ⚠️ `floor-ram-mb` (2026-12-23): the memory kept for the human was written here AND in
/// the memory door's file, 256 against 3072 MB on the same Linux: forge sized its jobs on one, the door judged on
/// the other. NEVER a RAM floor of forge's own again.
pub const RETIRED: &[(&str, &str)] = &[("floor-ram-mb", "admit's machine file, `floor-mb`: one memory reserve for the whole machine")];

/// The keys a project names, never a machine file (`fill_machine` does not ask for them).
pub const PROJECT_KEYS: &[&str] = &["name", "workdir"];

/// The value that turns each optional feature OFF, right on any machine. The ONE place these values live:
/// `fill_machine` writes them, `forge --install` and `forge --fill-machine` call it, tests and installers build
/// their files through it. ⚠️ NEVER write this list anywhere else (a copy drifts: 2026-12-20, a script of the
/// RAM disk's tests lacked `park` and refused every run once the key was born).
pub const OFF: &[(&str, &str)] = &[
    ("ceiling-mb", "none"),
    ("cache", "none"),
    ("evict-root", "none"),
    ("runner", "none"),
    ("make-room", "none"),
    ("bring-drive", "none"),
    ("linux", "none"),
    ("ceiling-exit", "none"),
    ("ram-target", "no"),
    ("needs", "none"),
    ("park", "none"),
    ("park-max-mb", "0"),
];

/// A machine file completed: every `OFF` key it lacks is appended with its off value, its text otherwise kept
/// byte for byte (comments, order); the keys appended are returned so the caller SAYS them. A machine key of
/// `REQUIRED` it lacks is a named refusal: no value fits every machine. Unknown or repeated keys: refused (`read`).
/// Expand, never contract: a new optional key reaches every machine OFF, the old binary never sees it because
/// `forge --install` completes the file beside the binary it installs (binary and file change together).
/// A `RETIRED` key's line is taken out (returned too, second list): every other line stays.
pub fn fill_machine(text: &str) -> Result<Filled, String> {
    let (text, dropped) = without_retired(text);
    let text = text.as_str();
    let m = read(text, "machine.conf")?;
    let missing: Vec<&str> = REQUIRED.iter().filter(|k| !PROJECT_KEYS.contains(k) && !m.contains_key(*k)).copied().collect();
    if !missing.is_empty() {
        return Err(format!("REFUSED: machine.conf: {} missing (no value fits every machine: write it)", missing.join(", ")));
    }
    let mut out = text.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let mut added = Vec::new();
    for (k, v) in OFF {
        if !m.contains_key(k) {
            out.push_str(&format!("{k} {v}\n"));
            added.push(*k);
        }
    }
    Ok(Filled { text: out, added, dropped })
}

/// What `fill_machine` made of a file: its text, the keys written off, the retired keys taken out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filled {
    pub text: String,
    pub added: Vec<&'static str>,
    pub dropped: Vec<&'static str>,
}

impl Filled {
    /// What the completion did to the file, one line per kind; nothing when every key was already written.
    pub fn said(&self) -> Vec<String> {
        let added = (!self.added.is_empty()).then(|| format!("{} added, each off", self.added.join(", ")));
        let owner = |k: &str| RETIRED.iter().find(|(r, _)| *r == k).map_or("", |(_, o)| *o);
        added.into_iter().chain(self.dropped.iter().map(|k| format!("{k} taken out ({})", owner(k)))).collect()
    }
}

fn without_retired(text: &str) -> (String, Vec<&'static str>) {
    let mut dropped = Vec::new();
    let kept: String = text
        .split_inclusive('\n')
        .filter(|l| match RETIRED.iter().find(|(k, _)| l.split_whitespace().next() == Some(*k)) {
            Some((k, _)) => {
                dropped.push(*k);
                false
            }
            None => true,
        })
        .collect();
    (kept, dropped)
}

/// A project's settings, read whole before anything runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The project's name (journal, eviction: its build directory is never evicted for itself).
    pub name: String,
    /// Where cargo runs, relative to the `forge.conf` folder (`.` = there).
    pub workdir: String,
    /// The build directory (`CARGO_TARGET_DIR`).
    pub target: String,
    /// TEMP, TMP and TMPDIR of the build (rustc and the tests write their scratch files there).
    pub temp: String,
    /// The machine-wide lock: one build at a time on the machine. Windows: a kernel mutex name.
    pub lock: String,
    /// Wall-clock budget of one cargo run; over it, cargo's own tree is stopped (exit 6).
    pub budget_s: u64,
    /// Floors in MB, 0 = not watched: free space of the build drive, commit headroom. ⚠️ The RAM floor is the
    /// memory door's (`forge_os::ram_floor_mb`), never a field here.
    pub floor_disk_mb: u64,
    pub floor_commit_mb: u64,
    /// Size ceiling of the build directory (without `incremental`), `None` = not judged.
    pub ceiling_mb: Option<u64>,
    /// Library cache folder (on a disk that survives the RAM disk), `None` = no cache.
    pub cache: Option<String>,
    /// PARK (2026-12-20): folder on a disk that survives the RAM disk where every evicted build directory is
    /// kept (`<park>/<name>`, only what changed written) and restored from; `None` = evicted is lost.
    pub park: Option<String>,
    /// Ceiling of the whole park in MB: the projects parked longest ago leave first (`park_trim`).
    pub park_max_mb: u64,
    /// Folder holding the build directories of every project: idle ones may be evicted. `None` = never.
    pub evict_root: Option<String>,
    /// The command forge starts INSTEAD of `cargo`, the cargo arguments appended (words split on spaces, no
    /// quoting). `None` = cargo. For a build that runs elsewhere (a WSL distribution, a container) while
    /// the floors that matter are this machine's: forge keeps the lock, floors, budget and eviction here.
    pub runner: Option<Vec<String>>,
    /// Commands that give memory back, tried in order when a floor is crossed and nothing idle is left to
    /// evict (`;` between commands, words split on spaces). Empty = none. forge measures again after each.
    pub make_room: Vec<Vec<String>>,
    /// The exit code by which the RUNNER says the build hit the memory door's ceiling where forge's own kernel
    /// ceiling cannot see it (a WSL runner applies `ADMIT_CEILING_MB` in its own scope). `None` = only the
    /// door's own ceiling counts. On that code the need grows and the build starts again, as on a hit.
    pub ceiling_exit: Option<i32>,
    /// `true` when the build directory lives on a RAM disk (Windows R:): what the build writes there is memory
    /// held by the disk's driver, out of the job's kernel ceiling, so the door counts it BESIDE the ceiling.
    /// A MACHINE key. `false` where the target is a real disk, or a tmpfs (Linux charges it to the job).
    pub ram_target: bool,
    /// The build's rank at the memory door (admit `priority`): a more important job (higher) may ask it
    /// to give way; it then stops and starts again by itself once that job is done.
    pub priority: u8,
    /// The door jobs this build NEEDS (admit `Request::needs`), by their ledger name, `;` between two; `none` =
    /// none. A needed job (a lease holding the build's own zone) is never asked to stop for this build, even
    /// while it waits: measured 2026-12-18/19, a build waiting for room released its own build zone (3,964 MB),
    /// refilled it, then waited 3 h for the room its refilled zone took. A PROJECT key; machines write `none`.
    pub needs: Vec<String>,
    /// The command that brings the build drive back when it is gone (a RAM disk the OS took away under memory
    /// exhaustion, a machine just started), words split on spaces. `None` = a missing drive is refused.
    /// A MACHINE key: only the machine knows how its drive comes back (Windows: the RAM disk's admin door).
    pub bring_drive: Option<Vec<String>>,
}

/// `{linux}` in a value: how THIS machine runs a Linux command (machine key `linux`, `none` = directly).
/// A Windows machine writes `linux wsl -d <distribution> -u root --`; a Linux machine `linux none`. A project
/// writes `runner {linux} sh build.sh` once, and the same forge.conf works on both (never WSL in a project).
pub const LINUX: &str = "{linux}";

/// Where a Linux build of project `name` lands: memory, never a Windows drive seen through WSL (slow, and SSD wear).
pub fn linux_target(name: &str) -> String {
    format!("/dev/shm/{name}")
}

/// `forge --linux`: the project text of the SAME project built by this machine's Linux (`{linux}`), its own name (its
/// need, lock and directory are never the Windows build's). The one way for every repository: no copied conf or script.
/// A project whose runner already goes through `{linux}` is refused: plain `forge` builds it there.
pub fn linux_project(text: &str) -> Result<String, String> {
    let key = |k: &str| text.lines().map(str::trim).find_map(|l| l.strip_prefix(k)?.strip_prefix(' ')).map(str::trim);
    if key("runner").is_some_and(|r| r.contains(LINUX)) {
        return Err("REFUSED: this project already builds on Linux (its `runner`): run forge without --linux".into());
    }
    let name = key("name").ok_or("REFUSED: forge.conf: \"name\" missing")?;
    let workdir = key("workdir").ok_or("REFUSED: forge.conf: \"workdir\" missing")?;
    Ok(format!("name {name}-linux\nworkdir {workdir}\nrunner {LINUX} env CARGO_TARGET_DIR={} cargo\n", linux_target("{name}")))
}

/// `forge --linux --install <binary> <folder>`: the command that copies the release binary into a folder of that Linux,
/// through the same runner: an absolute Linux path, or one relative to where forge runs. A Windows path is refused by
/// name (Git Bash rewrites `/usr/…` into one).
pub fn linux_install(runner: &[String], name: &str, binary: &str, folder: &str) -> Result<Vec<String>, String> {
    let through = runner.iter().position(|w| w == "env").ok_or("REFUSED: no Linux runner")?;
    if folder.contains([':', '\\']) {
        return Err(format!("REFUSED: {folder} is not a folder of the Linux side (from Git Bash write //usr/local/bin)"));
    }
    // Git Bash keeps a doubled first slash as written.
    let folder = format!("{}{}", if folder.starts_with('/') { "/" } else { "" }, folder.trim_matches('/'));
    let mut words = runner[..through].to_vec();
    words.extend(["install".into(), "-m".into(), "755".into(), format!("{}/release/{binary}", linux_target(name)), format!("{folder}/{binary}")]);
    Ok(words)
}

/// The door lease that declares the directory of a `forge --linux` build between two builds: memory (`/dev/shm`) this
/// system's own eviction never sees. The build `needs` it: never given back under a running build.
pub fn linux_lease(name: &str) -> String {
    format!("{name} build directory")
}

/// (what says the size of that directory, what gives it back), through the same runner; `None` = not a Linux runner.
/// `du` answers « <MB> <path> »; `rm` takes the whole directory: cargo makes it again.
pub fn linux_dir(runner: &[String], name: &str) -> Option<(Vec<String>, Vec<String>)> {
    let through = runner.iter().position(|w| w == "env")?;
    let with = |tail: &[&str]| runner[..through].iter().cloned().chain(tail.iter().map(|w| w.to_string())).chain([linux_target(name)]).collect::<Vec<_>>();
    Some((with(&["du", "-sm"]), with(&["rm", "-rf"])))
}

/// Words of one command; an empty command is refused by name.
fn words(key: &str, v: &str) -> Result<Vec<String>, String> {
    let w: Vec<String> = v.split_whitespace().map(String::from).collect();
    if w.is_empty() {
        return Err(format!("REFUSED: forge.conf: \"{key}\" holds an empty command"));
    }
    Ok(w)
}

/// The variable that overrides key `k` for one run. A caller that wants a bare forge removes it for EVERY key of `KEYS`.
pub fn env_key(k: &str) -> String {
    format!("FORGE_{}", k.to_ascii_uppercase().replace('-', "_"))
}

/// One file's keys; `label` names it in refusals.
fn read(text: &str, label: &str) -> Result<BTreeMap<&'static str, String>, String> {
    let mut m = BTreeMap::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(char::is_whitespace) else {
            return Err(format!("REFUSED: {label} line {}: \"{line}\" has no value", i + 1));
        };
        if let Some((_, owner)) = RETIRED.iter().find(|(x, _)| *x == k) {
            return Err(format!("REFUSED: {label} line {}: \"{k}\" left forge: {owner} (take the line out, or: forge --fill-machine <file>)", i + 1));
        }
        let Some(key) = KEYS.iter().find(|x| **x == k) else {
            return Err(format!("REFUSED: {label} line {}: unknown key \"{k}\" (known: {})", i + 1, KEYS.join(", ")));
        };
        if m.insert(*key, v.trim().to_string()).is_some() {
            return Err(format!("REFUSED: {label} line {}: \"{k}\" declared twice", i + 1));
        }
    }
    Ok(m)
}

/// The machine lock's name alone (`forge --hold-lock`, called from outside any project: WSL's cargo wrapper):
/// the machine file's `lock`, `FORGE_LOCK` winning for one run. Every other key of the file is still checked.
pub fn machine_lock(machine: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let m = read(machine, "machine.conf")?;
    env(&env_key("lock")).filter(|v| !v.is_empty()).or_else(|| m.get("lock").cloned()).ok_or_else(|| "REFUSED: machine.conf: \"lock\" missing".to_string())
}

/// The project part of a machine-wide run (`forge --evict-idle`, called by the machine's memory watcher,
/// outside any project): a name no project has and the current folder. Every other key is the machine's.
pub const MACHINE_RUN: &str = "name machine\nworkdir .\n";

/// The machine's settings alone (`forge --evict-idle`): the machine file read whole, as a build would read it.
pub fn machine_settings(machine: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Settings, String> {
    parse(MACHINE_RUN, machine, env)
}

/// Two layers, then the environment: the MACHINE file says where builds live on this machine (RAM disk,
/// lock, floors), the PROJECT's `forge.conf` says what it builds (name, workdir, budget) and wins over the
/// machine on any key it repeats; `FORGE_<KEY>` wins over both for one run. `{name}` in a value becomes the
/// project's name (`target R:\cargo-target\{name}` written once for every project).
/// WARNING: machine paths NEVER go in a project file: public repositories carry their forge.conf.
pub fn parse(project: &str, machine: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Settings, String> {
    let mut m = read(machine, "machine.conf")?;
    m.extend(read(project, "forge.conf")?);
    for k in KEYS {
        if let Some(v) = env(&env_key(k)).filter(|v| !v.is_empty()) {
            m.insert(k, v);
        }
    }
    let name = m.get("name").cloned().ok_or("REFUSED: forge.conf: \"name\" missing (every key is required; `none` turns an option off)")?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("REFUSED: forge.conf: name \"{name}\" must be letters, digits, - or _ (it names a folder)"));
    }
    let linux = m.get("linux").cloned().ok_or("REFUSED: forge.conf: \"linux\" missing (how this machine runs a Linux command, `none` = directly; every key is required)")?;
    let linux = if linux == "none" { String::new() } else { linux };
    let get = |k: &str| m.get(k).map(|v| v.replace("{name}", &name).replace(LINUX, &linux)).ok_or_else(|| format!("REFUSED: forge.conf: \"{k}\" missing (every key is required; `none` turns an option off)"));
    let num = |k: &str| -> Result<u64, String> { get(k)?.parse::<u64>().map_err(|_| format!("REFUSED: forge.conf: \"{k}\" must be a whole number")) };
    let opt = |k: &str| -> Result<Option<String>, String> { get(k).map(|v| if v == "none" { None } else { Some(v) }) };
    let ceiling_mb = match opt("ceiling-mb")? {
        None => None,
        Some(v) => Some(v.parse::<u64>().map_err(|_| "REFUSED: forge.conf: \"ceiling-mb\" must be a whole number or none".to_string())?),
    };
    // ⚠️ A park without a ceiling grows without end (« space is declared »): refused by name, never a default.
    let (park, park_max_mb) = (opt("park")?, num("park-max-mb")?);
    if park.is_some() && park_max_mb == 0 {
        return Err("REFUSED: forge.conf: \"park\" needs \"park-max-mb\" above 0 (a park without a ceiling fills its disk)".to_string());
    }
    Ok(Settings {
        name: get("name")?,
        workdir: get("workdir")?,
        target: get("target")?,
        temp: get("temp")?,
        lock: get("lock")?,
        budget_s: num("budget-s")?,
        floor_disk_mb: num("floor-disk-mb")?,
        floor_commit_mb: num("floor-commit-mb")?,
        ceiling_mb,
        cache: opt("cache")?,
        park,
        park_max_mb,
        evict_root: opt("evict-root")?,
        runner: opt("runner")?.map(|v| words("runner", &v)).transpose()?,
        make_room: match opt("make-room")? {
            None => Vec::new(),
            Some(v) => v.split(';').map(|c| words("make-room", c)).collect::<Result<_, _>>()?,
        },
        bring_drive: opt("bring-drive")?.map(|v| words("bring-drive", &v)).transpose()?,
        ram_target: match get("ram-target")?.as_str() {
            "yes" => true,
            "no" => false,
            v => return Err(format!("REFUSED: forge.conf: \"ram-target\" must be yes or no, not \"{v}\"")),
        },
        priority: get("priority")?.parse::<u8>().map_err(|_| "REFUSED: forge.conf: \"priority\" must be a number from 0 to 255 (0 background, 1 builds, 2 what the human waits for)".to_string())?,
        ceiling_exit: opt("ceiling-exit")?
            .map(|v| v.parse::<i32>().map_err(|_| "REFUSED: forge.conf: \"ceiling-exit\" must be an exit code or none".to_string()))
            .transpose()?,
        needs: needs_of(opt("needs")?)?,
    })
}

/// `needs` read: names between `;`, trimmed; an empty name is refused by name (it would match no job and
/// protect nothing, in silence).
fn needs_of(v: Option<String>) -> Result<Vec<String>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    v.split(';')
        .map(|n| n.trim().to_string())
        .map(|n| if n.is_empty() { Err("REFUSED: forge.conf: \"needs\" has an empty name (door job names between ;, or none)".to_string()) } else { Ok(n) })
        .collect()
}

/// The name a LINKED git worktree builds under: `{name}-wt-{folder}`, the folder's characters outside
/// `[A-Za-z0-9_-]` turned to `_`. WARNING: two checkouts of one repository MUST never share a build folder:
/// cargo then hands one checkout test binaries built from the other's sources (measured 2026-12-12: a
/// mutation bench ran 3 stale tests instead of 6 and called three guarded hunks blind). The main checkout
/// keeps the bare name (its build folder survives); `FORGE_NAME` still wins for one run.
pub fn worktree_name(name: &str, folder: &str) -> String {
    let folder: String = folder.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{name}-wt-{folder}")
}

/// The folder of the LINKED worktree `dir` lies in, None in a main checkout or outside git. `git_entry(a)` says
/// what `a/.git` is: None absent, Some(true) a FILE (a linked worktree), Some(false) a folder (the main checkout).
/// The NEAREST `.git` decides: a repository nested inside a worktree is its own checkout.
pub fn linked_worktree(dir: &std::path::Path, git_entry: &dyn Fn(&std::path::Path) -> Option<bool>) -> Option<String> {
    let (at, is_file) = dir.ancestors().find_map(|a| git_entry(a).map(|f| (a, f)))?;
    if is_file { at.file_name().map(|n| n.to_string_lossy().into_owned()) } else { None }
}

/// The name a checkout builds under when it is not its project's bare name: a linked worktree's own name, unless
/// `FORGE_NAME` (non-empty) is set, which wins as for every key (`parse` already applied it).
pub fn checkout_name(name: &str, linked: Option<&str>, env_name: Option<&str>) -> Option<String> {
    if env_name.is_some_and(|v| !v.is_empty()) {
        return None;
    }
    linked.map(|folder| worktree_name(name, folder))
}

/// `parse` with the project's name replaced by `name` (a linked worktree's own), every other key as `env` says.
pub fn parse_named(project: &str, machine: &str, env: &dyn Fn(&str) -> Option<String>, name: &str) -> Result<Settings, String> {
    let key = env_key("name");
    parse(project, machine, &|k| if k == key { Some(name.to_string()) } else { env(k) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The machine part every test starts from: the required keys, the rest completed by `fill_machine` (never a copy).
    const MACHINE: &str = "target R:\\cargo-target\\{name}\ntemp R:\\tmp\nlock Local\\x\nbudget-s 40\nfloor-disk-mb 2048\nfloor-commit-mb 0\npriority 1\nevict-root R:\\cargo-target\n";
    static FULL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("name p\nworkdir .\n{}", fill_machine(MACHINE).unwrap().text.replace("{name}", "p # build")));

    /// Every key is required or has its off value, never both, never neither; a machine file of the required keys
    /// alone is completed into one that reads whole, completing twice adds nothing, a required key missing is named.
    #[test]
    fn every_key_is_required_or_has_an_off_value() {
        for k in KEYS {
            let (req, off) = (REQUIRED.contains(k), OFF.iter().any(|(o, _)| o == k));
            assert!(req != off, "{k}: required {req}, off value {off}: exactly one");
        }
        assert_eq!(REQUIRED.len() + OFF.len(), KEYS.len(), "a key outside KEYS");
        let Filled { text: filled, added, .. } = fill_machine("target R:\\t\\{name}\ntemp R:\\tmp\nlock L\nbudget-s 40\nfloor-disk-mb 0\nfloor-commit-mb 0\npriority 1").unwrap();
        assert_eq!(added.len(), OFF.len());
        let s = machine_settings(&filled, &no_env).unwrap();
        assert_eq!((s.park, s.park_max_mb, s.cache, s.evict_root, s.ram_target), (None, 0, None, None, false));
        assert_eq!(fill_machine(&filled).unwrap(), Filled { text: filled.clone(), added: vec![], dropped: vec![] }, "completed twice");
        let kept = fill_machine("# mine\ntarget x\ntemp t\nlock L\nbudget-s 1\nfloor-disk-mb 0\nfloor-commit-mb 0\npriority 1\npark D:\\p\n").unwrap();
        assert!(kept.text.starts_with("# mine\ntarget x\n") && kept.text.contains("park D:\\p\n") && !kept.added.contains(&"park"), "a written value was touched");
        let err = fill_machine("temp t\nlock L\nbudget-s 1\nfloor-disk-mb 0\nfloor-commit-mb 0\n").unwrap_err();
        assert!(err.contains("target, priority missing"), "{err}");
        assert!(fill_machine("target x\nbogus 1\n").unwrap_err().contains("unknown key"));
    }

    /// One memory reserve for the machine: a file that still writes forge's own loses the line at the next install,
    /// is refused by the name of its owner anywhere else, and no key of forge can say it again.
    #[test]
    fn a_retired_key_leaves_the_machine_file_and_is_refused_with_its_owner() {
        let old = MACHINE.replace("floor-disk-mb 2048\n", "floor-disk-mb 2048\nfloor-ram-mb 256 # mine\n");
        let f = fill_machine(&old).unwrap();
        let said = f.said();
        assert!(said.len() == 2 && said[0].ends_with(" added, each off") && said[1].starts_with("floor-ram-mb taken out (admit's"), "{said:?}");
        assert_eq!((f.text, f.dropped), (fill_machine(MACHINE).unwrap().text, vec!["floor-ram-mb"]));
        let whole = fill_machine(MACHINE).unwrap().text;
        assert_eq!(fill_machine(&whole).unwrap().said(), Vec::<String>::new(), "nothing done, nothing said");
        let e = machine_settings(&old, &no_env).unwrap_err();
        assert!(e.contains("\"floor-ram-mb\" left forge") && e.contains("floor-mb"), "{e}");
        for (k, _) in RETIRED {
            assert!(!KEYS.contains(k), "{k} is read again");
        }
        assert!(!KEYS.iter().any(|k| k.contains("ram") && k.contains("floor")), "forge declares a memory reserve of its own");
    }

    #[test]
    fn priority_is_a_rank_from_0_to_255() {
        assert_eq!(parse(&FULL, "", &no_env).unwrap().priority, 1);
        assert_eq!(parse(&FULL.replace("priority 1", "priority 0"), "", &no_env).unwrap().priority, 0);
        assert!(parse(&FULL.replace("priority 1", "priority 256"), "", &no_env).unwrap_err().contains("0 to 255"));
        assert!(parse(&FULL.replace("priority 1\n", ""), "", &no_env).is_err());
    }

    /// The park is a folder with a ceiling, or `none`; a park without a ceiling, or no word at all, is refused.
    #[test]
    fn a_park_names_its_folder_and_its_ceiling() {
        let s = parse(&FULL.replace("park none\npark-max-mb 0", "park D:\\forge-park\npark-max-mb 9000"), "", &no_env).unwrap();
        assert_eq!((s.park.as_deref(), s.park_max_mb), (Some("D:\\forge-park"), 9000));
        assert_eq!(parse(&FULL, "", &no_env).unwrap().park, None);
        assert!(parse(&FULL.replace("park none", "park D:\\p"), "", &no_env).unwrap_err().contains("park-max-mb"), "a park without a ceiling was accepted");
        assert!(parse(&FULL.replace("park-max-mb 0\n", ""), "", &no_env).unwrap_err().contains("\"park-max-mb\" missing"));
    }

    #[test]
    fn needs_names_the_door_jobs_a_build_needs() {
        assert!(parse(&FULL, "", &no_env).unwrap().needs.is_empty());
        let two = parse(&FULL.replace("needs none", "needs coquille build zone ; bench VM"), "", &no_env).unwrap();
        assert_eq!(two.needs, ["coquille build zone", "bench VM"], "names kept whole, spaces inside, trimmed around");
        assert!(parse(&FULL.replace("needs none", "needs a;;b"), "", &no_env).unwrap_err().contains("empty name"));
        assert!(parse(&FULL.replace("needs none\n", ""), "", &no_env).unwrap_err().contains("\"needs\" missing"));
    }

    #[test]
    fn ram_target_is_yes_or_no() {
        assert!(!parse(&FULL, "", &no_env).unwrap().ram_target);
        assert!(parse(&FULL.replace("ram-target no", "ram-target yes"), "", &no_env).unwrap().ram_target);
        assert!(parse(&FULL.replace("ram-target no", "ram-target 1"), "", &no_env).unwrap_err().contains("yes or no"));
    }

    #[test]
    fn ceiling_exit_is_a_code_or_none() {
        assert_eq!(parse(&FULL, "", &no_env).unwrap().ceiling_exit, None);
        assert_eq!(parse(&FULL.replace("ceiling-exit none", "ceiling-exit 12"), "", &no_env).unwrap().ceiling_exit, Some(12));
        assert!(parse(&FULL.replace("ceiling-exit none", "ceiling-exit x"), "", &no_env).unwrap_err().contains("exit code"));
    }

    #[test]
    fn runner_and_make_room_split_into_commands_and_words() {
        let s = parse(&FULL, "", &no_env).unwrap();
        assert_eq!((s.runner, s.make_room.len(), s.bring_drive), (None, 0, None));
        let b = parse(&FULL.replace("bring-drive none", "bring-drive {linux} sh up.sh"), "", &no_env).unwrap();
        assert_eq!(b.bring_drive.unwrap(), ["sh", "up.sh"]);
        assert!(parse(&FULL.replace("bring-drive none\n", ""), "", &no_env).unwrap_err().contains("\"bring-drive\" missing"));
        let t = FULL.replace("runner none", "runner wsl -d arch  -- sh x.sh").replace("make-room none", "make-room a b ; c");
        let s = parse(&t, "", &no_env).unwrap();
        assert_eq!(s.runner.unwrap(), ["wsl", "-d", "arch", "--", "sh", "x.sh"]);
        assert_eq!(s.make_room, vec![vec!["a".to_string(), "b".into()], vec!["c".into()]]);
        assert!(parse(&FULL.replace("make-room none", "make-room a ; ; b"), "", &no_env).unwrap_err().contains("empty command"));
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_full_file_reads_whole() {
        let s = parse(&FULL, "", &no_env).unwrap();
        assert_eq!((s.target.as_str(), s.budget_s, s.floor_disk_mb, s.cache, s.evict_root.as_deref()), ("R:\\cargo-target\\p", 40, 2048, None, Some("R:\\cargo-target")));
    }

    #[test]
    fn missing_unknown_repeated_or_malformed_keys_are_refused() {
        assert!(parse(&FULL.replace("budget-s 40\n", ""), "", &no_env).unwrap_err().contains("\"budget-s\" missing"));
        assert!(parse(&format!("{}jobs 4\n", *FULL), "", &no_env).unwrap_err().contains("unknown key"));
        assert!(parse(&format!("{}name q\n", *FULL), "", &no_env).unwrap_err().contains("twice"));
        assert!(parse(&FULL.replace("budget-s 40", "budget-s forty"), "", &no_env).unwrap_err().contains("whole number"));
        assert!(parse(&FULL.replace("budget-s 40", "budget-s"), "", &no_env).unwrap_err().contains("no value"));
    }

    #[test]
    fn the_environment_overrides_one_key_for_one_run() {
        let env = |k: &str| (k == "FORGE_TARGET").then(|| "R:\\other".to_string());
        assert_eq!(parse(&FULL, "", &env).unwrap().target, "R:\\other");
        let env = |k: &str| (k == "FORGE_BUDGET_S").then(|| "90".to_string());
        assert_eq!(parse(&FULL, "", &env).unwrap().budget_s, 90);
    }

    /// `--linux`: the machine says how (`linux`), the project says nothing more. Sabotage: the Windows name kept.
    #[test]
    fn a_linux_build_is_the_same_project_through_this_machines_linux() {
        let machine = |l: &str| FULL.lines().filter(|x| !["name ", "workdir ", "runner ", "linux "].iter().any(|k| x.starts_with(k))).collect::<Vec<_>>().join("\n") + "\nlinux " + l + "\n";
        let text = linux_project("# c\nname app\nworkdir sub\n").unwrap();
        let s = parse(&text, &machine("wsl -d arch --"), &no_env).unwrap();
        assert_eq!((s.name.as_str(), s.workdir.as_str()), ("app-linux", "sub"));
        let runner = s.runner.unwrap();
        assert_eq!(runner.join(" "), "wsl -d arch -- env CARGO_TARGET_DIR=/dev/shm/app-linux cargo");
        assert_eq!(linux_install(&runner, "app-linux", "app", "/usr/local/bin/").unwrap().join(" "), "wsl -d arch -- install -m 755 /dev/shm/app-linux/release/app /usr/local/bin/app");
        assert_eq!(linux_install(&runner, "a", "app", "//usr/bin").unwrap().last().unwrap(), "/usr/bin/app");
        assert_eq!(linux_install(&runner, "a", "app", "release").unwrap().last().unwrap(), "release/app");
        assert!(linux_install(&runner, "a", "app", &format!("{}:/Git/usr/bin", 'D')).unwrap_err().contains("//usr/local/bin"));
        assert!(linux_install(&["cargo".into()], "a", "app", "/bin").is_err());
        let (size, back) = linux_dir(&runner, "app-linux").unwrap();
        assert_eq!(size.join(" "), "wsl -d arch -- du -sm /dev/shm/app-linux");
        assert_eq!(back.join(" "), "wsl -d arch -- rm -rf /dev/shm/app-linux");
        assert_eq!(linux_dir(&["cargo".into()], "app"), None);
        assert_eq!(linux_lease("app-linux"), "app-linux build directory");
        let here = parse(&text, &machine("none"), &no_env).unwrap().runner.unwrap();
        assert_eq!(here[0], "env", "on Linux itself: directly");
        assert!(linux_project("name p\nworkdir .\nrunner {linux} sh b.sh\n").unwrap_err().contains("already builds on Linux"));
        assert!(linux_project("workdir .\n").is_err() && linux_project("name p\n").is_err());
    }

    #[test]
    fn linux_names_how_this_machine_runs_a_linux_command() {
        let project = "name p\nworkdir .\nrunner {linux} sh build.sh\nmake-room {linux} sh a.sh ; {linux} sh b.sh\n";
        let machine = |l: &str| FULL.lines().filter(|x| !x.starts_with("name ") && !x.starts_with("workdir ") && !x.starts_with("runner ") && !x.starts_with("make-room ") && !x.starts_with("linux ")).collect::<Vec<_>>().join("\n") + "\nlinux " + l + "\n";
        let w = parse(project, &machine("wsl -d arch -u root --"), &no_env).unwrap();
        assert_eq!(w.runner.unwrap(), ["wsl", "-d", "arch", "-u", "root", "--", "sh", "build.sh"]);
        assert_eq!(w.make_room[1], ["wsl", "-d", "arch", "-u", "root", "--", "sh", "b.sh"]);
        let n = parse(project, &machine("none"), &no_env).unwrap();
        assert_eq!(n.runner.unwrap(), ["sh", "build.sh"]);
        assert_eq!(n.make_room, [vec!["sh", "a.sh"], vec!["sh", "b.sh"]]);
        let missing = FULL.replace("linux none\n", "");
        assert!(parse(&missing, "", &no_env).unwrap_err().contains("\"linux\" missing"));
    }

    #[test]
    fn the_machine_lock_is_read_alone_and_the_environment_wins() {
        let env = |k: &str| (k == "FORGE_LOCK").then(|| "Local\\y".to_string());
        assert_eq!(machine_lock("lock Local\\x\nbudget-s 40\n", &no_env).unwrap(), "Local\\x");
        assert_eq!(machine_lock("lock Local\\x\n", &env).unwrap(), "Local\\y");
        assert!(machine_lock("budget-s 40\n", &no_env).unwrap_err().contains("\"lock\" missing"));
        assert!(machine_lock("lokc x\n", &no_env).unwrap_err().contains("unknown key"));
    }

    #[test]
    fn the_machine_file_places_every_project_and_the_project_wins() {
        let machine = &fill_machine(MACHINE).unwrap().text;
        let s = parse("name abc\nworkdir rs\nbudget-s 90\n", machine, &no_env).unwrap();
        assert_eq!((s.target.as_str(), s.workdir.as_str(), s.budget_s), ("R:\\cargo-target\\abc", "rs", 90));
        assert!(parse("name a/b\nworkdir .\n", machine, &no_env).unwrap_err().contains("names a folder"));
        assert!(parse("workdir .\n", machine, &no_env).unwrap_err().contains("\"name\" missing"));
    }

    #[test]
    fn a_linked_worktree_builds_in_its_own_folder() {
        assert_eq!(worktree_name("p", "p-lot-c"), "p-wt-p-lot-c");
        assert_eq!(worktree_name("p", "a b.\u{e9}"), "p-wt-a_b__");
        let machine = "target R:\\cargo-target\\{name}\n";
        let env = |k: &str| (k == "FORGE_NAME").then(|| worktree_name("p", "x"));
        let full = format!("name p\nworkdir .\n{}", &FULL[FULL.find("temp").unwrap()..]);
        assert_eq!(parse(&full, machine, &env).unwrap().target, "R:\\cargo-target\\p-wt-x");
        use std::path::Path;
        let tree = |a: &Path| match a.to_str() {
            Some("/w/lot") => Some(true),
            Some("/w/main") | Some("/w/lot/inner") => Some(false),
            _ => None,
        };
        assert_eq!(linked_worktree(Path::new("/w/lot/rs/crate"), &tree).as_deref(), Some("lot"));
        assert_eq!(linked_worktree(Path::new("/w/main/rs"), &tree), None);
        assert_eq!(linked_worktree(Path::new("/w/lot/inner/x"), &tree), None, "the nearest .git decides");
        assert_eq!(linked_worktree(Path::new("/elsewhere"), &tree), None);
        assert_eq!(checkout_name("p", Some("lot"), None).as_deref(), Some("p-wt-lot"));
        assert_eq!(checkout_name("p", Some("lot"), Some("")).as_deref(), Some("p-wt-lot"), "an empty FORGE_NAME is unset");
        assert_eq!(checkout_name("p", Some("lot"), Some("mine")), None, "FORGE_NAME wins");
        assert_eq!(checkout_name("p", None, None), None);
        let budget = |k: &str| (k == "FORGE_BUDGET_S").then(|| "7".to_string());
        let named = parse_named(&full, machine, &budget, "p-wt-lot").unwrap();
        assert_eq!((named.name.as_str(), named.target.as_str(), named.budget_s), ("p-wt-lot", "R:\\cargo-target\\p-wt-lot", 7));
    }
}
