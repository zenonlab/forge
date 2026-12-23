//! forge's PURE decisions: floors, eviction order, fingerprint, what the library cache leaves out, exit codes.
//! No I/O here: every input is a value, so every rule is tested without a machine.
#![forbid(unsafe_code)]

mod cargo_door;
mod lend;
mod needs;
mod park;
mod waste;
pub use cargo_door::*;
pub use lend::*;
pub use needs::*;
pub use park::*;
pub use waste::*;

/// Exit codes, ONE table for every project (cargo's own code passes through otherwise).
/// WARNING: 4 and 6 are the codes the former compile-in-ram scripts used: callers keep working.
pub const REFUSED: i32 = 4;
pub const OVER_CEILING: i32 = 5;
pub const OVER_BUDGET: i32 = 6;
pub const CUT: i32 = 7;
/// THE TRINITY, rule 3 (2026-12-20): gave up waiting past `wait-limit-s` (for room, for cores, for a place). The
/// machine was busy, the code was never judged: a bench reads 3 as UNKNOWN (`unknown-code 3`), never RED.
pub const GAVE_UP: i32 = 3;

/// The exit code of a door error: `gave_up_words` (`admit::decide::GAVE_UP`, passed in: this crate is pure and
/// knows no door) ⇒ GAVE_UP, anything else ⇒ REFUSED.
pub fn door_exit(error: &str, gave_up_words: &str) -> i32 {
    if error.contains(gave_up_words) { GAVE_UP } else { REFUSED }
}

/// What the machine has left, in MB; `None` = this OS cannot tell (said once, never guessed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub disk_mb: Option<u64>,
    pub ram_mb: Option<u64>,
    pub commit_mb: Option<u64>,
}

/// The floors (MB, 0 = not watched).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Floors {
    pub disk_mb: u64,
    pub ram_mb: u64,
    pub commit_mb: u64,
}

/// `Some(what)` when a watched floor is crossed, naming every crossed one with its numbers.
pub fn crossed(r: Reading, f: Floors) -> Option<String> {
    let parts: Vec<String> = [("build drive free", r.disk_mb, f.disk_mb), ("free RAM", r.ram_mb, f.ram_mb), ("commit left", r.commit_mb, f.commit_mb)]
        .iter()
        .filter_map(|(n, v, floor)| match v {
            Some(v) if *floor > 0 && v < floor => Some(format!("{n} {v} MB (floor {floor})")),
            _ => None,
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// The floors this OS cannot read although they are watched (told once at start).
pub fn blind(r: Reading, f: Floors) -> Vec<&'static str> {
    [("floor-disk-mb", r.disk_mb, f.disk_mb), ("admit floor-mb", r.ram_mb, f.ram_mb), ("floor-commit-mb", r.commit_mb, f.commit_mb)]
        .iter()
        .filter(|(_, v, floor)| *floor > 0 && v.is_none())
        .map(|(n, _, _)| *n)
        .collect()
}

/// A build directory another project left: its name, when it was last built (seconds), its path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Idle {
    pub name: String,
    pub last_built: u64,
}

/// Eviction order: least recently built first, then by name (same order on every machine).
/// WARNING: on demand only (a floor crossed), never by a clock: an idle project costs nothing until
/// someone needs the room.
pub fn eviction_order(mut idle: Vec<Idle>, own: &str, keep: &[&str]) -> Vec<String> {
    idle.retain(|i| i.name != own && !keep.contains(&i.name.as_str()));
    idle.sort_by(|a, b| a.last_built.cmp(&b.last_built).then_with(|| a.name.cmp(&b.name)));
    idle.into_iter().map(|i| i.name).collect()
}

/// The memory door's name of the lease the idle build directories hold (one per machine, `forge --evict-idle`).
pub const BUILD_DIRS_LEASE: &str = "forge build dirs";
/// Below this, idle build directories are not worth a lease (a waiting request would gain nothing).
pub const LEASE_MIN_MB: u64 = 64;

/// What the watcher does with the door lease of the idle build directories (operator, 2026-12-19: « everything goes
/// through the door »; R: held 3.9 GB of idle build directories the door could not release, a 13.6 GB request waited
/// for hours). `held` = the MB of the lease the door has now (`None` = none), `idle_mb` = what the idle directories
/// hold now. Declared again only when it moved by a quarter or 256 MB: every ledger write wakes every waiter.
#[derive(Debug, PartialEq, Eq)]
pub enum LeaseStep {
    Keep,
    Declare(u64),
    End,
}

/// What a lease holds now: its keepers in the door's ledger say it lives, `declared` how much it was declared for (a size
/// nobody noted counts 0: it is declared again). A size whose keeper is gone is under no lease.
pub fn held_lease(keepers: &[u32], declared: Option<u64>) -> Option<u64> {
    keepers.first().map(|_| declared.unwrap_or(0))
}

pub fn lease_step(held: Option<u64>, idle_mb: u64) -> LeaseStep {
    match held {
        _ if idle_mb < LEASE_MIN_MB => {
            if held.is_some() {
                LeaseStep::End
            } else {
                LeaseStep::Keep
            }
        }
        Some(mb) if mb.abs_diff(idle_mb) < (mb / 4).max(256) => LeaseStep::Keep,
        _ => LeaseStep::Declare(idle_mb),
    }
}

/// The number a tool's answer starts with (`du -sm`: « 729 <path> »); `None` = it said no number.
pub fn first_number(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse().ok()
}

/// FNV-1a 64 over every part (with a separator, so ["ab","c"] differs from ["a","bc"]), in hex.
pub fn fingerprint(parts: &[&[u8]]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.iter().chain(std::iter::once(&0xffu8)) {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{h:016x}")
}

/// What the library cache never keeps: `incremental` (our own code's cache, rewritten at every change:
/// keeping it would write to the SSD at every build) and forge's own marks.
pub fn cache_leaves_out(relative: &str) -> bool {
    relative.split(['/', '\\']).any(|c| c == "incremental") || relative == STAMP || relative == CACHE_MARK
}

/// One watch turn with a floor still crossed after eviction gave nothing: `make-room` ran (`ran`, any of
/// its commands) and the floor is `cleared` or not. Returns (cut now, grace used from now on).
/// WARNING: memory given back is handed over in the SECONDS that follow (a stopped VM's pages reach the host
/// once the guest drops and compacts them: measured 06/12/2026), so the FIRST turn that made room never
/// cuts; a later turn whose room did not clear the floor cuts. No make-room = cut at once (as before).
pub fn cut_after_room(ran: bool, cleared: bool, grace_used: bool) -> (bool, bool) {
    match (ran, cleared) {
        (_, true) => (false, grace_used),
        (false, false) => (true, grace_used),
        (true, false) if !grace_used => (false, true),
        (true, false) => (true, true),
    }
}

// ───────────────────────── The arbiter: as many builds as the machine holds, never more ─────────────────────────
// Operator, 06/12/2026: a small machine runs the most projects at once, each as fast as it can, and the human
// always wins. forge NEVER predicts what the human does (infinite): it reads what the kernel measures NOW
// (RAM available, Linux memory pressure) and gives way. A project's need is MEASURED on THIS machine (peak of
// its last build, per job), never typed: the same project needs more or less on another machine.

/// The WSL scope a build started through `wsl -d <distro> ...` runs in: `(distro, unit)`, the unit named after
/// this forge (`forge-<pid>.scope`, unique while it lives). The runner names its systemd scope by
/// `FORGE_WSL_SCOPE`, and the memory door reads that scope's own memory (admit `wsl_unit`) instead of counting the
/// whole ceiling as « may still take » while the same pages already sit in the WSL pool: counted TWICE, a VM or a
/// second build beside it was refused for memory nobody held (08/12/2026).
/// `None` for any runner that is not `wsl`/`wsl.exe` with a plain `-d <distro>` (letters, digits, `. _ -`):
/// the build is then counted whole, the safe direction.
pub fn wsl_scope(runner: &[String], pid: u32) -> Option<(String, String)> {
    let first = runner.first()?.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    if first != "wsl" && first != "wsl.exe" {
        return None;
    }
    let at = runner.iter().take_while(|w| *w != "--").position(|w| w == "-d" || w == "--distribution")?;
    let distro = runner.get(at + 1)?;
    let plain = !distro.is_empty() && distro != "." && distro != ".." && distro.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    plain.then(|| (distro.clone(), format!("forge-{pid}")))
}

/// The variables forge OWNS in a build's environment, handed to cargo itself as `--config env.<VAR>` pairs with
/// `force = true`: cargo ranks its command line above every config file (cargo book, « Configuration », command-line
/// overrides), so a user config whose `[env]` forces another folder can never override forge's again.
/// ⚠️ An environment variable alone is NOT enough: a config `[env]` entry with `force = true` beats it, silently.
/// Paid 17/12/2026: the machine's cargo config forced TEMP to one common RAM-disk folder that a restart had removed;
/// every link failed (LNK1104) while forge showed its own per-project temp. `value` is a TOML literal string (no
/// escapes: a Windows path keeps its backslashes); a path holding `'` cannot be one, so nothing is returned and
/// the plain variables stay (said by the caller). The pairs go right after a leading `+toolchain` (rustup reads it
/// first), before the subcommand: global options of cargo.
pub fn with_owned_env(cargo_args: &[String], temp: &str) -> Option<Vec<String>> {
    if temp.contains(['\'', '\n', '\r']) {
        return None;
    }
    let at = usize::from(cargo_args.first().is_some_and(|a| a.starts_with('+')));
    let pairs = OWNED_ENV.iter().flat_map(|v| ["--config".to_string(), format!("env.{v}.value='{temp}'"), "--config".to_string(), format!("env.{v}.force=true")]);
    Some(cargo_args[..at].iter().cloned().chain(pairs).chain(cargo_args[at..].iter().cloned()).collect())
}

/// The temp variables a build gets, the same in the environment and in `owned_env_config`.
pub const OWNED_ENV: [&str; 3] = ["TEMP", "TMP", "TMPDIR"];

/// Memory pressure as the kernel tells it: RAM available under the machine's reserve, or (Linux) tasks stalled
/// on memory more than `PRESSURE_FULL_PCT` of the last 10 s (`/proc/pressure/memory`, "full avg10"): the
/// machine is swapping, every program slows down. `None` readings never count as pressure (said, not guessed).
pub fn pressure(ram_mb: Option<u64>, reserve_mb: u64, full_avg10: Option<f64>) -> bool {
    ram_mb.is_some_and(|r| reserve_mb > 0 && r < reserve_mb) || full_avg10.is_some_and(|p| p > PRESSURE_FULL_PCT)
}

/// Share of the last 10 s where EVERY task waited on memory, above which the machine is thrashing (%).
pub const PRESSURE_FULL_PCT: f64 = 1.0;

/// Has the BUILD run past its budget? The time spent waiting at the memory door is not the build's: it is taken
/// off. ⚠️ NEVER the wall clock alone: on 2026-12-13 a build waited 10 min for room, was admitted the moment
/// memory came back, and was cut OVER BUDGET at once without compiling one crate.
pub fn over_budget(elapsed: std::time::Duration, waited: std::time::Duration, budget: std::time::Duration) -> bool {
    elapsed.saturating_sub(waited) >= budget
}

/// The line a build says when the memory door refused what forge's own arithmetic admitted. ⚠️ NEVER silent:
/// the wait that follows held a place for 18 min with no line (2026-12-07). It names the door's reason and what
/// forge does next (make-room first when the project declares one), and that the place stays held meanwhile.
/// ⚠️ NEVER the word `REFUSED` in it: this build goes on, and a bench reads that word as the CAUSE of a red
/// (assay `red_lines`; 2026-12-13 a mutant that broke a test was reported « REFUSED … waiting at the door »).
pub fn door_refused(refusal: &str, make_room: bool) -> String {
    let next = if make_room { "make-room, then waiting" } else { "no make-room declared: waiting" };
    format!("not admitted yet ({}) — {next} at the door (this build's place stays held)", refusal.replace("REFUSED", "refused for now"))
}

/// "full avg10" of `/proc/pressure/memory` (kernel Documentation/accounting/psi.rst: lines `some ...` and
/// `full avg10=X avg60=Y avg300=Z total=N`). `None` when absent or unreadable.
pub fn psi_full_avg10(text: &str) -> Option<f64> {
    text.lines().find(|l| l.starts_with("full "))?.split_whitespace().find_map(|w| w.strip_prefix("avg10="))?.parse().ok()
}

/// What a build under pressure does. `youngest` = it started last among the running builds (it lost the
/// least work); `alone` = no other build runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Yield {
    /// Keep going (an older build, or nothing smaller to try).
    Keep,
    /// Stop the tree and start again with this many jobs once admitted (cargo keeps what was compiled).
    Retry { jobs: u32 },
}

/// Stall above which a lone one-job build is CUT, and for how long (systemd-oomd's documented defaults,
/// oomd.conf `DefaultMemoryPressureLimit=60%`, `DefaultMemoryPressureDurationSec=30s`: the kernel's memory
/// killer of the OS acts there). ⚠️ NEVER `PRESSURE_FULL_PCT` for a cut: measured 06/12/2026 on the 2 GB
/// bench VM, the coquille alone on one job was cut at full avg10 1.1 % with 1 399 MB still left. Giving way
/// is undone by the next turn; a cut throws the build away.
pub const CUT_FULL_PCT: f64 = 60.0;
pub const CUT_FULL_FOR_S: u64 = 30;

/// Whether a lone build on ONE job (nothing smaller to try) is cut: the kernel has stalled every task
/// `CUT_FULL_PCT` of the time for `CUT_FULL_FOR_S` (`high_for_s` = seconds full avg10 has stayed at or above
/// it), or, ONLY where the kernel reports no stall (`kernel_watches` false: Windows, macOS), the machine's
/// reserve is being eaten (memory left under admit's `floor-mb`). Otherwise it keeps going.
/// ⚠️ NEVER the reserve alone where the kernel watches: measured 06/12/2026 on the 2 GB bench VM, the coquille
/// alone on one job was cut at 217 MB left (reserve 256) with full avg10 under 1 %: thrown away 234 s in, on a
/// machine that held it. There the kernel's own last resort is aimed at the build (oom_score_adj 1000, forge-os
/// `start`): on true exhaustion the kernel kills the build, never the human's programs.
pub fn cut_alone(reserve_eaten: bool, kernel_watches: bool, high_for_s: Option<u64>) -> bool {
    (reserve_eaten && !kernel_watches) || high_for_s.is_some_and(|s| s >= CUT_FULL_FOR_S)
}

pub fn on_pressure(youngest: bool, alone: bool, jobs: u32) -> Yield {
    if !youngest || (alone && jobs <= 1) {
        Yield::Keep
    } else {
        Yield::Retry { jobs: if alone { (jobs / 2).max(1) } else { jobs } }
    }
}


/// File written in a build directory after each build: its mtime is "last built" for eviction.
pub const STAMP: &str = ".forge-last";
/// File a build keeps LOCKED in its build directory for its whole life. ⚠️ Its name is read OUTSIDE forge (the
/// Windows RAM disk service, `disque-ram-service.cs`, evicts only a directory whose marker it can lock): NEVER rename.
pub const BUILDING: &str = ".forge-building";
/// File of the library cache holding the fingerprint it was written under.
pub const CACHE_MARK: &str = ".forge-fingerprint";
/// `forge --install`: the name the installed binary is renamed to before the new one is copied in
/// (`<stem>.old-<tag><ext>`). WARNING: renaming aside is OBLIGATORY: Windows refuses to overwrite a
/// running exe but lets it be renamed; a copy over it would fail half the time (a hook is running it).
pub fn aside_name(file: &str, tag: &str) -> String {
    let (stem, ext) = split_ext(file);
    format!("{stem}.old-{tag}{ext}")
}

/// `forge --install`: why the built binary must not be installed, when a source of the project was written
/// AFTER it (times in milliseconds since the epoch; `newest` = the newest source and its path). 2026-12-17: a
/// test build of the new sources, then `--install` copied the release binary of the hour before, without a
/// word; the new gates were "unknown". WARNING: never install a binary older than its sources: the fix is
/// `forge build --release` first, never a skipped check.
/// `seen_ms` = the newest source cargo had before it when it last found EVERY release binary up to date
/// (`builds_every_release_binary`). A test file or a lock line that enters no binary leaves the file's time where it was:
/// 2026-12-18 and 2026-12-23, the build this message asks for was a no-op and the install stayed refused forever.
pub fn stale_install(built_ms: u128, seen_ms: Option<u128>, newest: Option<(u128, &str)>) -> Option<String> {
    match newest {
        Some((ms, path)) if ms > built_ms.max(seen_ms.unwrap_or(0)) => Some(format!("the release binary is older than {path} (forge build --release first)")),
        _ => None,
    }
}

/// The file beside installed binaries that declares their MIRRORS: copies another installer keeps elsewhere
/// (a service's protected copy), each with the command that refreshes it. Written by that installer, never by forge.
pub const MIRRORS_FILE: &str = "forge-mirrors.conf";

/// One mirror: `<folder> | <program> [<arg>...]` (arguments split on whitespace; a folder may hold spaces).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mirror {
    pub folder: String,
    pub program: String,
    pub args: Vec<String>,
}

/// Reads `MIRRORS_FILE`: one mirror per line, `#` comments and blank lines skipped; a line without its folder or
/// its refresh command is refused BY NAME (a mirror nobody can refresh would stay stale in silence).
pub fn parse_mirrors(text: &str) -> Result<Vec<Mirror>, String> {
    let mut out = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (folder, cmd) = line.split_once(" | ").ok_or_else(|| format!("{MIRRORS_FILE}:{}: `<folder> | <refresh command>`", n + 1))?;
        let mut words = cmd.split_whitespace().map(String::from);
        let program = words.next().ok_or_else(|| format!("{MIRRORS_FILE}:{}: no refresh command", n + 1))?;
        if folder.trim().is_empty() {
            return Err(format!("{MIRRORS_FILE}:{}: no folder", n + 1));
        }
        out.push(Mirror { folder: folder.trim().to_string(), program, args: words.collect() });
    }
    Ok(out)
}

/// What `forge --install` does with one mirror after installing `file`: `None` = nothing (the mirror does not keep
/// this binary, or it is already the same bytes); `Some(true)` = run its refresh command; after the refresh, a
/// mirror still different is a FAILED install (`Some(false)`): never a stale copy left in silence.
pub fn mirror_step(holds_file: bool, same_bytes: bool, refreshed: bool) -> Option<bool> {
    if !holds_file || same_bytes {
        return None;
    }
    Some(!refreshed)
}

/// `forge --install`: which names of the destination folder are old copies of `file` (made by
/// `aside_name`, or by hand under the same shape: `<stem>.old-<anything><ext>`). Every one is removed;
/// the OS refuses the ones a process still holds (Windows), which are then kept and said, never guessed.
pub fn old_copies(file: &str, names: &[String]) -> Vec<String> {
    let (stem, ext) = split_ext(file);
    let head = format!("{stem}.old-");
    names
        .iter()
        .filter(|n| n.len() > head.len() + ext.len() && n.starts_with(&head) && n.ends_with(ext))
        .cloned()
        .collect()
}

fn split_ext(file: &str) -> (&str, &str) {
    match file.rfind('.') {
        Some(i) if i > 0 => (&file[..i], &file[i..]),
        _ => (file, ""),
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    #[test]
    fn idle_build_dirs_are_a_door_lease_declared_again_only_when_they_moved() {
        assert_eq!(lease_step(None, 3900), LeaseStep::Declare(3900), "idle build directories nobody declared");
        assert_eq!(lease_step(Some(3900), 4000), LeaseStep::Keep, "re-declared for 100 MB: every waiter woken for nothing");
        assert_eq!(lease_step(Some(3900), 2900), LeaseStep::Declare(2900), "a lease 1 GB too big");
        assert_eq!(lease_step(Some(300), 600), LeaseStep::Declare(600), "doubled, under 256 MB of change kept");
        assert_eq!(lease_step(Some(300), 555), LeaseStep::Keep);
        assert_eq!(lease_step(Some(3900), 10), LeaseStep::End, "nothing idle left, the lease kept");
        assert_eq!(lease_step(None, 63), LeaseStep::Keep, "a lease for nothing");
        assert_eq!(lease_step(None, 64), LeaseStep::Declare(64));
        assert_eq!(held_lease(&[7], Some(3900)), Some(3900));
        assert_eq!(held_lease(&[7], None), Some(0), "alive, its size lost: declared again");
        assert_eq!(held_lease(&[], Some(3900)), None, "its keeper is gone: under no lease, whatever was noted");
        assert_eq!(first_number("729\t/dev/shm/app\n"), Some(729));
        assert_eq!((first_number(""), first_number("du: no")), (None, None));
    }
}

#[cfg(test)]
mod install_tests {
    use super::*;

    #[test]
    fn an_old_copy_is_the_binary_renamed_aside_and_nothing_else() {
        assert_eq!(aside_name("sg.exe", "7"), "sg.old-7.exe");
        assert_eq!(aside_name("sg", "7"), "sg.old-7");
        let names: Vec<String> = ["sg.exe", "sg.old-7.exe", "sg.old-2026-12-11.exe", "sg.old-.exe", "sgx.old-1.exe", "sg.old-1.pdb", "other.old-1.exe"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(old_copies("sg.exe", &names), vec!["sg.old-7.exe", "sg.old-2026-12-11.exe"]);
        let unix: Vec<String> = ["sg", "sg.old-7", "sg.old-1.exe"].iter().map(|s| s.to_string()).collect();
        assert_eq!(old_copies("sg", &unix), vec!["sg.old-7", "sg.old-1.exe"]);
    }

    #[test]
    fn a_binary_older_than_a_source_is_never_installed() {
        let why = stale_install(1_000, None, Some((1_001, "src/lib.rs"))).expect("a source written after the build: refused");
        assert!(why.contains("src/lib.rs") && why.contains("forge build --release"), "{why}");
        assert_eq!(stale_install(1_000, None, Some((1_000, "src/lib.rs"))), None, "same instant: the build saw it");
        assert_eq!(stale_install(1_000, None, Some((999, "src/lib.rs"))), None, "older source: installed");
        assert_eq!(stale_install(1_000, None, None), None, "no source found: installed");
    }

    #[test]
    fn a_source_cargo_already_judged_never_blocks_an_install() {
        assert_eq!(stale_install(1_000, Some(2_000), Some((2_000, "tests/cli.rs"))), None, "cargo saw it and kept the binary");
        assert!(stale_install(1_000, Some(2_000), Some((2_001, "tests/cli.rs"))).is_some(), "written after cargo looked");
        assert_eq!(stale_install(3_000, Some(2_000), Some((2_500, "src/lib.rs"))), None, "the binary itself is younger");
    }
}

#[cfg(test)]
mod tests {
    use super::rebuilt_line;

    #[test]
    fn the_rebuilt_line_names_only_profiles_that_rebuilt() {
        let u = |p: &str, r, t| (p.to_string(), r, t);
        assert_eq!(rebuilt_line(&[u("debug", 3, 120), u("release", 0, 80)], Some(3), false), "rebuilt: debug 3 of 120 units");
        assert_eq!(rebuilt_line(&[u("debug", 0, 120), u("release", 0, 80)], Some(0), false), "rebuilt: nothing (200 units up to date)");
        assert_eq!(rebuilt_line(&[u("debug", 0, 0)], Some(0), false), "rebuilt: nothing (0 units up to date)");
    }

    /// forge's temp reaches cargo's COMMAND LINE, forced, for every owned variable, after a `+toolchain` and before
    /// the subcommand: a user config `[env]` can no longer override it (17/12/2026: LNK1104 on a removed folder).
    #[test]
    fn the_build_temp_is_forced_on_cargos_command_line() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let t = "/build/p/tmp";
        let got = super::with_owned_env(&a(&["build", "-q"]), t).unwrap();
        assert_eq!(got.len(), 2 + 4 * super::OWNED_ENV.len(), "{got:?}");
        assert_eq!(&got[got.len() - 2..], &a(&["build", "-q"])[..], "the subcommand must come after the global options: {got:?}");
        for v in super::OWNED_ENV {
            let value = format!("env.{v}.value='{t}'");
            let force = format!("env.{v}.force=true");
            let i = got.iter().position(|x| *x == value).unwrap_or_else(|| panic!("{v} value missing: {got:?}"));
            assert_eq!(got[i - 1], "--config", "{got:?}");
            let j = got.iter().position(|x| *x == force).unwrap_or_else(|| panic!("{v} not forced: {got:?}"));
            assert_eq!(got[j - 1], "--config", "{got:?}");
        }
        let tc = super::with_owned_env(&a(&["+nightly", "test"]), t).unwrap();
        assert_eq!((tc[0].as_str(), tc[1].as_str(), tc.last().unwrap().as_str()), ("+nightly", "--config", "test"), "{tc:?}");
        assert_eq!(super::with_owned_env(&a(&["build"]), "/build/it's"), None, "a quote cannot live in a TOML literal string");
        assert_eq!(super::OWNED_ENV, ["TEMP", "TMP", "TMPDIR"]);
    }

    /// A door refusal is said with its reason and the next step, never a silent wait (07/12/2026: 18 min).
    #[test]
    fn a_door_refusal_is_said_with_what_comes_next() {
        let r = "REFUSED by the memory door: bench VM holds 2600 MB";
        let l = super::door_refused(r, true);
        assert!(l.contains("bench VM holds 2600 MB") && l.contains("make-room, then waiting") && l.contains("place stays held"), "{l}");
        assert!(super::door_refused(r, false).contains("no make-room declared"));
    }

    /// 2026-12-13: a mutant that broke a test was reported « REFUSED … waiting at the door » by the bench.
    #[test]
    fn a_waiting_build_never_says_refused() {
        let l = super::door_refused("REFUSED by the memory door: bench VM holds 2600 MB", false);
        assert!(!l.contains("REFUSED") && l.starts_with("not admitted yet"), "{l}");
    }

    /// 2026-12-13: a build admitted after a 10 min wait at the door was cut OVER BUDGET before compiling anything.
    #[test]
    fn a_wait_at_the_door_never_counts_in_the_budget() {
        let s = std::time::Duration::from_secs;
        assert!(!super::over_budget(s(700), s(600), s(600)), "100 s of build for 600: within");
        assert!(super::over_budget(s(1200), s(600), s(600)), "600 s of build: over");
        assert!(super::over_budget(s(601), s(0), s(600)), "no wait: the wall clock is the build");
        assert!(!super::over_budget(s(5), s(10), s(600)), "a wait longer than the clock never underflows");
    }

    #[test]
    fn make_room_is_followed_by_one_new_count_of_the_jobs() {
        // 08/12/2026: 4 jobs counted beside a running VM, make-room stopped it, the 4 were kept (55.0 s).
        assert!(super::readmit_after_room(false, true));
        // Once only, and only when make-room may have freed something.
        assert!(!super::readmit_after_room(true, true));
        assert!(!super::readmit_after_room(false, false));
    }

    #[test]
    fn a_build_still_refused_takes_the_most_jobs_the_door_grants() {
        // Still refused: the most jobs the door grants (08/12 numbers: 7 of 8 fit, never halved to 4), one when
        // none fits, then the door's wait; never asked above the refused count.
        let need = super::Need { per_job_mb: 552, whole_mb: 9241, inside_mb: 2644 };
        let door = |j: u32| super::ceiling(Some(need), need.reserve(j), 0).0 + 512 <= 7344;
        assert_eq!(super::fewer_jobs(8, door), Some(7));
        assert_eq!((super::fewer_jobs(12, |_| false), super::fewer_jobs(2, |_| true), super::fewer_jobs(1, |_| true)), (Some(1), Some(1), None));
        assert_eq!(super::fewer_jobs(8, |j| j < 8), Some(7));
    }

    /// The door's promises to a VM shrink the jobs to what the door will grant, never a wait (07/12/2026 numbers).
    #[test]
    fn room_counts_what_the_door_promised_beside_builds() {
        let need = Some(Need { per_job_mb: 537, whole_mb: 6_444, inside_mb: 0 });
        let r = room(9_592, 3_072, 0, 2_593);
        assert_eq!(r, 3_927);
        let Admit::Start { jobs } = admit(r, 0, need, 12) else { panic!("a build alone always starts") };
        assert!(need.unwrap().reserve(jobs) <= r, "{jobs} jobs reserve more than the door grants");
        assert_eq!(room(1_000, 3_072, 0, 0), 0);
    }

    use super::*;

    #[test]
    fn a_floor_is_crossed_only_when_watched_and_known() {
        let f = Floors { disk_mb: 2048, ram_mb: 0, commit_mb: 3072 };
        assert_eq!(crossed(Reading { disk_mb: Some(4000), ram_mb: Some(10), commit_mb: Some(5000) }, f), None);
        let c = crossed(Reading { disk_mb: Some(1000), ram_mb: Some(10), commit_mb: Some(100) }, f).unwrap();
        assert!(c.contains("build drive free 1000 MB (floor 2048)") && c.contains("commit left 100 MB (floor 3072)") && !c.contains("RAM"), "{c}");
        assert_eq!(crossed(Reading::default(), f), None);
        assert_eq!(blind(Reading::default(), f), vec!["floor-disk-mb", "floor-commit-mb"]);
    }

    #[test]
    fn eviction_takes_the_oldest_idle_first_and_never_the_project_itself() {
        let i = |n: &str, t| Idle { name: n.into(), last_built: t };
        let order = eviction_order(vec![i("own", 1), i("b", 30), i("a", 10), i("c", 10), i("tmp", 0)], "own", &["tmp"]);
        assert_eq!(order, vec!["a", "c", "b"]);
    }

    #[test]
    fn the_fingerprint_sees_every_byte_and_every_boundary() {
        assert_ne!(fingerprint(&[b"ab", b"c"]), fingerprint(&[b"a", b"bc"]));
        assert_ne!(fingerprint(&[b"x"]), fingerprint(&[b"y"]));
        assert_eq!(fingerprint(&[b"x"]), fingerprint(&[b"x"]));
    }

    #[test]
    fn making_room_grants_one_turn_of_grace_then_cuts() {
        assert_eq!(cut_after_room(false, false, false), (true, false), "nothing to make room with: cut");
        assert_eq!(cut_after_room(true, true, false), (false, false), "room made and floor cleared: go on, grace kept");
        assert_eq!(cut_after_room(true, false, false), (false, true), "first room not enough yet: one turn of grace");
        assert_eq!(cut_after_room(true, false, true), (true, true), "grace already used: cut");
        assert_eq!(cut_after_room(false, true, true), (false, true));
    }

    #[test]
    fn the_cache_never_keeps_incremental_nor_forge_marks() {
        assert!(cache_leaves_out("debug/incremental/a-1/s"));
        assert!(cache_leaves_out("release\\incremental"));
        assert!(cache_leaves_out(STAMP));
        assert!(!cache_leaves_out("debug/deps/libfoo.rlib"));
    }

    #[test]
    fn the_arbiter_fills_the_machine_and_never_more() {
        // Room for 3 jobs of 1000 MB on 16 cores: 3 jobs. Room for 0 beside a running build: wait.
        let big = Some(Need { per_job_mb: 1000, whole_mb: 99_000, inside_mb: 0 });
        assert_eq!(admit(3500, 2, big, 16), Admit::Start { jobs: 3 });
        assert_eq!(admit(500, 1, big, 16), Admit::Wait);
        // Never more jobs than cores; alone always starts, even with no room (pressure halves it later).
        assert_eq!(admit(99_000, 0, Some(Need { per_job_mb: 100, whole_mb: 99_000, inside_mb: 0 }), 8), Admit::Start { jobs: 8 });
        assert_eq!(admit(0, 0, big, 8), Admit::Start { jobs: 1 });
        // A build whose whole peak fits gets every core, though jobs × per job would not fit.
        let small = Need { per_job_mb: 200, whole_mb: 600, inside_mb: 0 };
        assert_eq!(admit(700, 3, Some(small), 32), Admit::Start { jobs: 32 });
        assert_eq!(small.reserve(32), 600);
        assert_eq!(small.reserve(2), 400);
        assert_eq!(Need { per_job_mb: 200, whole_mb: 50, inside_mb: 0 }.reserve(4), 200, "never less than one job");
        // Never measured here: alone (its measure), on 1 GB a job, never beside another build.
        assert_eq!(admit(99_000, 0, None, 4), Admit::Start { jobs: 4 });
        assert_eq!(admit(99_000, 1, None, 4), Admit::Wait);
        assert_eq!(admit(1500, 0, None, 4), Admit::Start { jobs: 1 }, "a small machine: one job, never every core");
        assert_eq!(admit(0, 0, None, 4), Admit::Start { jobs: 1 });
    }

    #[test]
    fn pressure_is_what_the_kernel_says_never_a_guess() {
        assert!(pressure(Some(900), 1000, None));
        assert!(!pressure(Some(900), 0, None), "no reserve declared: RAM alone never counts");
        assert!(!pressure(None, 1000, None), "unread is not pressure");
        let psi = "some avg10=12.50 avg60=3.00 avg300=1.00 total=1\nfull avg10=4.20 avg60=1.00 avg300=0.10 total=2\n";
        assert_eq!(psi_full_avg10(psi), Some(4.2));
        assert!(pressure(Some(9000), 1000, psi_full_avg10(psi)));
        assert_eq!(psi_full_avg10("some avg10=1.00\n"), None);
    }

    #[test]
    fn under_pressure_the_youngest_gives_way_and_a_lone_build_shrinks() {
        assert_eq!(on_pressure(false, false, 4), Yield::Keep, "an older build keeps its work");
        assert_eq!(on_pressure(true, false, 4), Yield::Retry { jobs: 4 }, "the youngest waits for room, same jobs");
        assert_eq!(on_pressure(true, true, 4), Yield::Retry { jobs: 2 }, "alone: half the jobs");
        assert_eq!(on_pressure(true, true, 1), Yield::Keep, "alone with 1 job: nothing smaller (floors decide)");
    }

    #[test]
    fn a_lone_build_is_cut_only_where_the_os_own_killer_would_act() {
        assert!(!cut_alone(false, true, None), "no stall at all: keep");
        assert!(!cut_alone(false, true, Some(CUT_FULL_FOR_S - 1)), "a stall not yet held 30 s: keep");
        assert!(cut_alone(false, true, Some(CUT_FULL_FOR_S)), "held at 60 % for 30 s: cut");
        assert!(cut_alone(true, false, None), "no kernel stall reported (Windows, macOS), reserve eaten: cut");
        assert!(!cut_alone(true, true, None), "the kernel watches and reports no stall: the reserve alone never cuts (VM, 217 MB, 06/12)");
        assert!(cut_alone(true, true, Some(CUT_FULL_FOR_S)), "the kernel watches and the stall is held: cut");
        assert!(pressure(None, 0, Some(1.1)) && CUT_FULL_PCT > 1.1, "1.1 % (VM, 06/12) gives way, never cuts");
    }

    #[test]
    fn the_need_is_measured_alone_and_never_overwritten_by_a_crowded_build() {
        assert_eq!(measured_per_job(8000, 5000, 3, true, None), Some(1000));
        assert_eq!(measured_per_job(8000, 5000, 3, false, Some(700)), Some(700), "crowded: keep the lone measure");
        assert_eq!(measured_per_job(8000, 5000, 3, false, None), Some(1000), "nothing known: a safe over-estimate");
        assert_eq!(measured_per_job(8000, 9000, 3, true, Some(700)), Some(700), "nothing used: keep");
    }
}

#[cfg(test)]
mod gave_up_tests {
    use super::*;

    /// A wait that reached its limit is 3 (UNKNOWN to a bench), every other door error stays 4 (REFUSED).
    #[test]
    fn a_wait_past_its_limit_exits_unknown_never_refused() {
        let words = "gave up after ";
        assert_eq!(door_exit("REFUSED by the memory door: gave up after 600 s of waiting (wait-limit-s…)", words), GAVE_UP);
        assert_eq!(door_exit("REFUSED by the memory door: memory left 10 MB < …", words), REFUSED);
        assert_eq!(GAVE_UP, 3, "the fleet's unknown-code");
        assert!(![REFUSED, OVER_CEILING, OVER_BUDGET, CUT].contains(&GAVE_UP), "one meaning per code");
    }
}
