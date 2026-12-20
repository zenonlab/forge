//! forge's PURE decisions: floors, eviction order, fingerprint, what the library cache leaves out, exit codes.
//! No I/O here: every input is a value, so every rule is tested without a machine.
#![forbid(unsafe_code)]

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
    [("floor-disk-mb", r.disk_mb, f.disk_mb), ("floor-ram-mb", r.ram_mb, f.ram_mb), ("floor-commit-mb", r.commit_mb, f.commit_mb)]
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

/// What one more build may start with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admit {
    /// Start with this many cargo jobs (at least 1), reserving `jobs × need per job`.
    Start { jobs: u32 },
    /// Not enough room beside the builds running: wait for one of them to end (the kernel wakes the waiter).
    Wait,
}

/// A project's need on THIS machine, measured by its last lone build (MB): its biggest single process (what
/// one more cargo job costs), the whole build's peak (a build rarely runs all its jobs at once) and what it
/// writes to a RAM disk counted INSIDE its own ceiling (`inside_mb`: a runner's tmpfs target, reported by the
/// runner; 0 when none). ⚠️ That disk is paid ONCE per build, never per job: counted in each job, 2.6 GB of
/// tmpfs became « 2 531 MB a job » and a 12-core machine built on one job (08/12/2026: 2 min 50 s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Need {
    pub per_job_mb: u64,
    pub whole_mb: u64,
    pub inside_mb: u64,
}

impl Need {
    /// What a build with `jobs` jobs reserves: never more than its measured peak, never less than one job;
    /// its in-ceiling RAM disk once, on top of the jobs.
    /// ⚠️ NOT jobs × per job alone: measured 06/12/2026, assay reserved 6.3 GB that way for a build that took a
    /// few hundred MB, and a 4th project waited for RAM nobody used.
    pub fn reserve(self, jobs: u32) -> u64 {
        let least = self.per_job_mb.saturating_add(self.inside_mb);
        (self.per_job_mb.saturating_mul(u64::from(jobs.max(1))).saturating_add(self.inside_mb)).min(self.whole_mb.max(least)).max(least)
    }
}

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

/// The need as the NEXT build can really use it: its in-ceiling RAM disk can never grow by more than the room
/// that disk had left after the last successful build (`free_mb`, reported by the runner: a tmpfs is capped by its
/// own size, so pages beyond it cannot exist). The cut comes off the whole too, never below one job and the disk.
/// ⚠️ The STORED need is never lowered by this (measured_need keeps the biggest growth: an emptied disk refills).
/// Paid 08/12/2026: a `cargo test` right after a full build asked its 3 607 MB of tmpfs growth again while that
/// tmpfs, already full of the build, had 2 538 MB left: refused by the memory door three benches in a row.
pub fn bounded_by_disk(need: Need, free_mb: Option<u64>) -> Need {
    match free_mb {
        Some(free) if free < need.inside_mb => {
            let cut = need.inside_mb - free;
            Need { per_job_mb: need.per_job_mb, whole_mb: need.whole_mb.saturating_sub(cut).max(need.per_job_mb.saturating_add(free)), inside_mb: free }
        }
        _ => need,
    }
}

/// One more build of a project whose need is `need` (`None` = never measured on this machine).
/// Room for this build's jobs (MB): RAM left − the machine's reserve − what the running builds reserved and may
/// still take − what the memory door promised to jobs that are NOT builds (a VM, local AI).
/// ⚠️ The door's promises MUST be subtracted: the door counts them, so an arbiter that does not chooses jobs the
/// door then makes WAIT, silently, for memory only that job's end gives back (07/12/2026: 12 jobs, 6 444 MB,
/// beside a bench VM that may still take 2 593; the bench step was cut at 120 s and its forge left waiting).
pub fn room(ram_mb: u64, reserve_mb: u64, builds_reserved_mb: u64, door_promised_mb: u64) -> u64 {
    ram_mb.saturating_sub(reserve_mb).saturating_sub(builds_reserved_mb).saturating_sub(door_promised_mb)
}

/// `room_mb` = `room`: RAM available now − the machine's reserve − the running builds − the door's other promises.
/// ⚠️ A build ALONE always starts (1 job at least): refusing it would never finish anything; the pressure
/// watch then halves its jobs. A never-measured project starts only ALONE (its first build is its measure).
pub fn admit(room_mb: u64, running: usize, need: Option<Need>, cores: u32) -> Admit {
    let cores = cores.max(1);
    match need {
        // Never measured: alone, on what the memory left allows at UNMEASURED_JOB_MB a job (1 at least).
        None if running == 0 => Admit::Start { jobs: (room_mb / UNMEASURED_JOB_MB).clamp(1, u64::from(cores)) as u32 },
        None => Admit::Wait,
        Some(n) => {
            // Its whole peak fits: every core. Otherwise as many jobs as fit, one job's cost each.
            // The in-ceiling RAM disk is taken from the room ONCE, before the jobs share the rest.
            let fits = if n.reserve(cores) <= room_mb {
                cores
            } else {
                (room_mb.saturating_sub(n.inside_mb) / n.per_job_mb.max(1)).min(u64::from(cores)) as u32
            };
            if fits >= 1 {
                Admit::Start { jobs: fits }
            } else if running == 0 {
                Admit::Start { jobs: 1 }
            } else {
                Admit::Wait
            }
        }
    }
}

/// Memory pressure as the kernel tells it: RAM available under the machine's reserve, or (Linux) tasks stalled
/// on memory more than `PRESSURE_FULL_PCT` of the last 10 s (`/proc/pressure/memory`, "full avg10"): the
/// machine is swapping, every program slows down. `None` readings never count as pressure (said, not guessed).
pub fn pressure(ram_mb: Option<u64>, reserve_mb: u64, full_avg10: Option<f64>) -> bool {
    ram_mb.is_some_and(|r| reserve_mb > 0 && r < reserve_mb) || full_avg10.is_some_and(|p| p > PRESSURE_FULL_PCT)
}

/// Share of the last 10 s where EVERY task waited on memory, above which the machine is thrashing (%).
pub const PRESSURE_FULL_PCT: f64 = 1.0;

/// What one job of a NEVER-measured project is assumed to cost (MB), until its first build measures it.
/// ⚠️ Prudent on purpose: measured 06/12/2026, the coquille's first build on every core of a 2 GB machine
/// stalled it (SSH unreachable) before the first watch turn. Too high only slows a first build; too low
/// freezes a small machine.
pub const UNMEASURED_JOB_MB: u64 = 1024;

/// The least ceiling any build gets (MB): cargo and one rustc commit a few hundred MB just to start; a
/// measure below it (a tiny project, a test double) would make a ceiling nothing can start under.
pub const CEILING_FLOOR_MB: u64 = 512;

/// The memory ceiling a build asks the door (admit) for, `(min, max)` MB; the door gives whatever fits between
/// them, decided under its lock, and the kernel enforces it. Measured: at least what the arbiter reserved, up
/// to TWICE the measured whole (a build may grow past its last measure: a new dependency, a bigger crate).
/// Never measured: at least one job's assumed cost, up to all the room (its first build is its measure).
/// ⚠️ NEVER a ceiling equal to the measure alone: a build 1 MB bigger than last time would fail every time.
/// 🛑 The in-ceiling RAM disk (`inside_mb`) is in the MAX only, never in the MIN: it is a GUESS of what this build
/// will write (the biggest growth ever, a test run right after its build writes nearly nothing), and the kernel
/// holds the build under whatever the door gives, so a guess too low costs a turn (killed AT the ceiling, need
/// grown by what the disk took: `grown_need`), never the machine. In the min it refused, three benches in a row,
/// a `cargo test` asking 2 543 MB of disk it never wrote (09/12/2026).
pub fn ceiling(need: Option<Need>, reserved_mb: u64, room_mb: u64) -> (u64, u64) {
    match need {
        Some(n) => {
            let jobs = reserved_mb.saturating_sub(n.inside_mb).max(n.per_job_mb);
            let min = jobs.max(CEILING_FLOOR_MB);
            (min, n.whole_mb.saturating_mul(2).max(min.saturating_add(n.inside_mb)))
        }
        None => (UNMEASURED_JOB_MB.max(CEILING_FLOOR_MB), room_mb.max(UNMEASURED_JOB_MB)),
    }
}

/// The range asked again after a build failed AT `hit_mb` (this run): its floor is half as much again as the
/// ceiling that failed, never at or under it. 🛑 2026-12-20: the coquille failed 8 times in a row at ~4.4 GB, its
/// need « grown » to 13 GB, because the floor (its jobs only, never its RAM disk: 09/12) fell back under the
/// ceiling that had just failed and the door gave that floor again: an endless loop of the same failure. Now the
/// door gives more or the build waits for it (a bounded wait: wait-limit-s).
pub fn above_hit((min_mb, max_mb): (u64, u64), hit_mb: Option<u64>) -> (u64, u64) {
    let Some(h) = hit_mb else { return (min_mb, max_mb) };
    let min = min_mb.max(h.saturating_add(h / 2));
    (min, max_mb.max(min))
}

/// The need after a build failed AT its ceiling (the door says it hit it): its whole is twice that ceiling,
/// so the next turn asks for more. ⚠️ Written ONLY on a hit: any other failure measures nothing.
/// The `jobs` jobs together held more than the ceiling, so ONE job is deemed to need twice its share
/// (`2 × ceiling / jobs`): ⚠️ without it a per-job need measured too low keeps buying as many jobs as before
/// in the next, too small, ceiling, and the build fails at it again and again (07/12/2026: assay, 34 MB a job
/// recorded, 12 jobs failed at 512, 702, 692 then 644 MB).
/// The in-ceiling RAM disk is kept and left out of the jobs' share (it does not grow with the jobs).
/// 🛑 `disk_at_hit_mb` = what the runner's RAM disk had grown by when the kernel stopped it (its report on the
/// ceiling-exit code): that part of the ceiling went to the DISK, so it grows the disk (twice it), never the jobs'
/// share. Without it a disk-heavy build killed at a small ceiling would inflate the per-job need forever (never
/// lowered), and every later build would run on fewer jobs.
pub fn grown_need(known: Option<Need>, ceiling_mb: u64, jobs: u32, disk_at_hit_mb: Option<u64>) -> Need {
    let whole = ceiling_mb.saturating_mul(2).max(known.map_or(0, |n| n.whole_mb));
    let known_inside = known.map_or(0, |n| n.inside_mb);
    let (inside, jobs_part) = match disk_at_hit_mb {
        Some(d) => (known_inside.max(d.saturating_mul(2)), ceiling_mb.saturating_sub(d).saturating_mul(2)),
        None => (known_inside, ceiling_mb.saturating_mul(2).saturating_sub(known_inside)),
    };
    let share = jobs_part / u64::from(jobs.max(1));
    Need { per_job_mb: known.map_or(UNMEASURED_JOB_MB, |n| n.per_job_mb).max(share).min(whole), whole_mb: whole, inside_mb: inside }
}

/// The need written after a build that SUCCEEDED: neither its job peak nor its whole ever goes DOWN.
/// ⚠️ NEVER the measured values alone: a small incremental build measures little (one small crate, 34 MB a
/// job), the next full build would then start with as many jobs in too small a ceiling and fail at it, every
/// time (06/12/2026: forge killed at 512 MB, 1024 after; 07/12: assay, four failures in a row). A need too
/// high only costs parallelism; one too low costs the build.
/// ⚠️ ONE exception, a change of method: the first build whose runner reports its in-ceiling disk replaces a
/// known per-job need measured WITHOUT that report (it held the disk, divided by the jobs: 08/12/2026, the
/// coquille's 2 531 MB a job were its 2.6 GB of tmpfs). Never lowered again afterwards.
pub fn measured_need(known: Option<Need>, measured: Need) -> Need {
    let whole = measured.whole_mb.max(known.map_or(0, |n| n.whole_mb));
    let method_changed = measured.inside_mb > 0 && known.is_some_and(|n| n.inside_mb == 0);
    let known_job = if method_changed { 0 } else { known.map_or(0, |n| n.per_job_mb) };
    Need {
        per_job_mb: measured.per_job_mb.max(known_job).min(whole),
        whole_mb: whole,
        inside_mb: measured.inside_mb.max(known.map_or(0, |n| n.inside_mb)),
    }
}

/// The need to store after a SUCCESSFUL build, and whether it is PROVISIONAL (measured crowded), or None to keep
/// what is stored. A crowded build counts the others' memory as its own: written only when nothing is known, and
/// then PROVISIONAL. ⚠️ The first LONE success REPLACES a provisional need (never `measured_need`'s maximum):
/// 12/12/2026, pw-mcp-proxy's first build ran beside four others and stored 18 572 MB a job; kept as a floor, the
/// door refused every later build of a 200 MB crate, forever.
pub fn next_need(known: Option<Need>, known_provisional: bool, measured: Need, crowded: bool) -> Option<(Need, bool)> {
    match (crowded, known) {
        (true, Some(_)) => None,
        (true, None) => Some((measured, true)),
        (false, Some(_)) if known_provisional => Some((measured, false)),
        (false, k) => Some((measured_need(k, measured), false)),
    }
}

/// The need the door ADMITS with: a provisional (crowded) need is no measure, so the build runs as an unmeasured
/// one (alone, `None`); otherwise the stored need bounded by its RAM disk's room (`bounded_by_disk`).
pub fn admitted_need(stored: Option<Need>, provisional: bool, disk_free_mb: Option<u64>) -> Option<Need> {
    if provisional {
        return None;
    }
    stored.map(|n| bounded_by_disk(n, disk_free_mb))
}

/// What a RUNNER measured where forge cannot see (a WSL runner's rustc and tmpfs live in the Linux VM): the file
/// named by `FORGE_REPORT`, one `key MB` a line. `process-peak-mb` = its biggest single process (one job's cost),
/// `ram-disk-mb` = what the build wrote to a RAM disk counted in its own ceiling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub process_peak_mb: Option<u64>,
    pub ram_disk_mb: Option<u64>,
    /// `ram-disk-free-mb`: the room that RAM disk has left once the build is over (its own size cap minus what it
    /// holds): the most the next build can write there (`bounded_by_disk`).
    pub ram_disk_free_mb: Option<u64>,
}

/// Reads a runner's report. ⚠️ An unknown key or a value that is not a number REFUSES the whole report (named):
/// a half-read report would measure a need from a guess.
pub fn parse_report(text: &str) -> Result<Report, String> {
    let mut r = Report::default();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (key, value) = line.split_once(' ').ok_or_else(|| format!("report line without a value: {line}"))?;
        let mb: u64 = value.trim().parse().map_err(|_| format!("report value is not MB: {line}"))?;
        match key {
            "process-peak-mb" => r.process_peak_mb = Some(mb),
            "ram-disk-mb" => r.ram_disk_mb = Some(mb),
            "ram-disk-free-mb" => r.ram_disk_free_mb = Some(mb),
            _ => return Err(format!("unknown report key: {key}")),
        }
    }
    Ok(r)
}

/// The need a SUCCEEDED build measured: `took_mb` = the RAM it took as the machine saw it, over `jobs` jobs;
/// `process_peak_mb` = the biggest process the OS saw; `report` = what the runner saw.
/// ⚠️ A runner's process peak IS one job's cost: never `took / jobs`, which holds its RAM disk and the page
/// cache (08/12/2026: 2 531 MB « a job » for a rustc of far less). Without a report, the larger of the two.
pub fn measured_from(took_mb: u64, jobs: u32, process_peak_mb: Option<u64>, whole_mb: u64, report: Report) -> Option<Need> {
    let per_job = match report.process_peak_mb.filter(|m| *m > 0) {
        Some(p) => Some(p),
        None => measured_per_job(took_mb, 0, jobs, true, None).max(process_peak_mb.filter(|m| *m > 0)),
    }?;
    let inside = report.ram_disk_mb.unwrap_or(0);
    Some(Need { per_job_mb: per_job, whole_mb: whole_mb.max(per_job.saturating_add(inside)), inside_mb: inside })
}

/// What a build first writes to a RAM-disk target, before any measure (a first cargo build of a mid project).
pub const UNMEASURED_DISK_MB: u64 = 2048;

/// What a build wrote to its target: its own tree after minus before (MB). A target that shrank (cargo removed
/// stale files) wrote nothing more to keep.
pub fn own_growth_mb(before_mb: u64, after_mb: u64) -> u64 {
    after_mb.saturating_sub(before_mb)
}

/// The memory the door holds BESIDE a build's ceiling: what it may write to its RAM-disk target (that memory
/// belongs to the disk's driver, never to the job). Twice the biggest growth measured, as for the ceiling.
/// 0 when the target is not a RAM disk.
/// 🛑 `in_ceiling_disk` = the runner reported its own RAM disk (a WSL tmpfs, counted INSIDE the ceiling): the build
/// target then lives THERE, the machine's RAM disk only sees what was really measured on it (twice it), never the
/// 512 MB floor (09/12/2026: 512 MB held beside every coquille build for 7 MB ever written to R:). Derived, never
/// a project key: a project cannot forget it.
/// 🛑 `already_mb` = what the target already holds on the RAM disk when the build starts: those pages are ALREADY
/// taken from the machine (the door reads them in the memory left), so only the rest of the measured growth can
/// still come. Paid on 2026-12-19: forge's own rebuild asked 2 × 2 332 MB beside (the growth of a build from an
/// EMPTY target) on top of a 2 GB target already there: 5 366 MB asked for ~1 GB of need, 56 min waiting with
/// 7 GB free. The floor stays (a rebuild after a dependency change writes new files beside the old ones).
pub fn beside_mb(ram_target: bool, measured_disk_mb: Option<u64>, in_ceiling_disk: bool, already_mb: u64) -> u64 {
    if !ram_target {
        return 0;
    }
    match measured_disk_mb {
        Some(d) if in_ceiling_disk => d.saturating_mul(2),
        Some(d) => d.saturating_sub(already_mb).saturating_mul(2).max(CEILING_FLOOR_MB),
        None => UNMEASURED_DISK_MB,
    }
}

/// Ask the arbiter again after the door refused and make-room ran? Only when make-room is declared (it may have
/// freed memory the first count could not see, a stopped VM) and only ONCE per build (`already`): a second ask
/// would loop with `fewer_jobs`.
pub fn readmit_after_room(already: bool, make_room: bool) -> bool {
    make_room && !already
}

/// Has the BUILD run past its budget? The time spent waiting at the memory door is not the build's: it is taken
/// off. ⚠️ NEVER the wall clock alone: on 2026-12-13 a build waited 10 min for room, was admitted the moment
/// memory came back, and was cut OVER BUDGET at once without compiling one crate.
pub fn over_budget(elapsed: std::time::Duration, waited: std::time::Duration, budget: std::time::Duration) -> bool {
    elapsed.saturating_sub(waited) >= budget
}

/// The jobs to ask for when the door still refuses after make-room: the MOST below `jobs` that `fits` (the door
/// would grant that many now), 1 when none does (then the build waits at the door: a lone one-job build is the
/// least it can be), `None` at one job.
/// ⚠️ NEVER a blind halving: 8 jobs refused for 228 MB were halved to 4 while 7 fitted, and a full rebuild took
/// 56.8 s where its critical path is 23.8 s (2026-12-08). `fits` is asked from the top down, so it is asked at most
/// `jobs - 1` times.
pub fn fewer_jobs(jobs: u32, fits: impl Fn(u32) -> bool) -> Option<u32> {
    (jobs > 1).then(|| (1..jobs).rev().find(|&j| fits(j)).unwrap_or(1))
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
/// reserve is being eaten (memory left under `floor-ram-mb`). Otherwise it keeps going.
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

/// Need per job measured from one build: RAM available at start minus the lowest seen during it, over its
/// jobs. `None` when nothing was measured. Kept ONLY when the build ran alone or nothing was known yet:
/// builds beside it would be counted as its own (an over-estimate, safe, replaced by the next lone build).
pub fn measured_per_job(start_mb: u64, lowest_mb: u64, jobs: u32, alone: bool, known: Option<u64>) -> Option<u64> {
    let used = start_mb.saturating_sub(lowest_mb);
    if used == 0 || (!alone && known.is_some()) {
        return known;
    }
    Some(used.div_ceil(u64::from(jobs.max(1))).max(1))
}


/// File written in a build directory after each build: its mtime is "last built" for eviction.
pub const STAMP: &str = ".forge-last";
/// File a build keeps LOCKED in its build directory for its whole life. ⚠️ Its name is read OUTSIDE forge (the
/// Windows RAM disk service, `disque-ram-service.cs`, evicts only a directory whose marker it can lock): NEVER rename.
pub const BUILDING: &str = ".forge-building";
/// File of the library cache holding the fingerprint it was written under.
pub const CACHE_MARK: &str = ".forge-fingerprint";
/// File of a parked build directory: when it was last parked (seconds since the epoch), for `park_trim`.
pub const PARK_MARK: &str = ".forge-parked";

/// One file of a tree, as the park compares it: relative path, size, modification time (ns since the epoch).
pub type Listed = (String, u64, u128);

/// PARK (2026-12-20, operator: « every time it empties, it lands on the SSD, and it never rewrites what is
/// already there »): what to copy and what to delete so that `to` becomes `from`. A file is copied only when
/// absent or different in size or time; same size and same time = NOTHING written (cargo itself judges
/// freshness by time, so a file with its time kept is the same artifact). Deleted: what `from` no longer has.
/// ⚠️ One pass over each list (a map), never a list searched per file: a build directory holds 10 000+ files.
pub fn sync_plan(from: &[Listed], to: &[Listed]) -> (Vec<String>, Vec<String>) {
    let have: std::collections::HashMap<&str, (u64, u128)> = to.iter().map(|(p, s, t)| (p.as_str(), (*s, *t))).collect();
    let copy = from.iter().filter(|(p, s, t)| have.get(p.as_str()) != Some(&(*s, *t))).map(|(p, _, _)| p.clone()).collect();
    let keep: std::collections::HashSet<&str> = from.iter().map(|(p, _, _)| p.as_str()).collect();
    let delete = to.iter().filter(|(p, _, _)| !keep.contains(p.as_str())).map(|(p, _, _)| p.clone()).collect();
    (copy, delete)
}

/// One parked project: name, bytes it holds on the park disk, when it was last parked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parked {
    pub name: String,
    pub bytes: u64,
    pub parked_at: u64,
}

/// The park never grows without end (« space is declared »): above `max_mb`, the projects parked longest ago
/// leave first, never `keep` (the one just parked). Returns the names to remove.
pub fn park_trim(mut parked: Vec<Parked>, max_mb: u64, keep: &str) -> Vec<String> {
    let cap = max_mb.saturating_mul(1024 * 1024);
    let mut total: u64 = parked.iter().map(|p| p.bytes).sum();
    parked.sort_by(|a, b| a.parked_at.cmp(&b.parked_at).then_with(|| a.name.cmp(&b.name)));
    let mut out = Vec::new();
    for p in parked {
        if total <= cap {
            break;
        }
        if p.name != keep {
            total = total.saturating_sub(p.bytes);
            out.push(p.name);
        }
    }
    out
}

/// Reads a park mark: `<seconds since the epoch> <bytes kept>`. Anything else = `None` (that project is then
/// unknown to the trim, never guessed).
pub fn park_mark(text: &str) -> Option<(u64, u64)> {
    let mut w = text.split_whitespace();
    let at = w.next()?.parse().ok()?;
    let bytes = w.next()?.parse().ok()?;
    w.next().is_none().then_some((at, bytes))
}

/// What a parked build directory never holds: what the library cache leaves out, its own scratch folder
/// (`tmp`, the build's temp) and the build's lock marker.
pub fn park_leaves_out(relative: &str) -> bool {
    cache_leaves_out(relative) || relative == "tmp" || relative.starts_with("tmp/") || relative.starts_with("tmp\\") || relative == BUILDING || relative == PARK_MARK || relative.ends_with(".forge-part")
}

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
pub fn stale_install(built_ms: u128, newest: Option<(u128, &str)>) -> Option<String> {
    match newest {
        Some((ms, path)) if ms > built_ms => Some(format!("the release binary is older than {path} (forge build --release first)")),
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
mod park_tests {
    use super::*;

    fn l(p: &str, s: u64, t: u128) -> Listed {
        (p.to_string(), s, t)
    }

    /// Parking writes only what changed: same size and time = nothing; changed or new = copied; gone = deleted.
    #[test]
    fn parking_never_rewrites_what_the_park_already_holds() {
        let from = [l("a", 10, 1), l("b", 20, 2), l("c", 30, 3), l("e", 5, 9)];
        let to = [l("a", 10, 1), l("b", 20, 1), l("c", 31, 3), l("d", 40, 4)];
        let (copy, delete) = sync_plan(&from, &to);
        assert_eq!(copy, vec!["b", "c", "e"], "a file already parked was written again, or a changed one skipped");
        assert_eq!(delete, vec!["d"]);
        assert_eq!(sync_plan(&from, &from), (vec![], vec![]), "parking an unchanged tree wrote something");
    }

    /// Above its cap, the park drops the projects parked longest ago, never the one just parked; under it, none.
    #[test]
    fn the_park_is_capped_oldest_first_never_the_one_just_parked() {
        let mb = 1024 * 1024;
        let p = |n: &str, m: u64, at: u64| Parked { name: n.into(), bytes: m * mb, parked_at: at };
        let all = vec![p("new", 400, 30), p("old", 300, 10), p("mid", 300, 20)];
        assert_eq!(park_trim(all.clone(), 1000, "new"), Vec::<String>::new(), "removed under the cap");
        assert_eq!(park_trim(all.clone(), 700, "new"), vec!["old"]);
        assert_eq!(park_trim(all.clone(), 300, "new"), vec!["old", "mid"]);
        assert_eq!(park_trim(vec![p("old", 900, 1), p("new", 400, 30)], 300, "old"), vec!["new"], "the project just parked was removed");
    }

    /// A park mark is exactly `<when> <bytes>`; anything else is unknown, never guessed.
    #[test]
    fn a_park_mark_is_when_and_how_big_or_unknown() {
        assert_eq!(park_mark("1797730000 2400000000\n"), Some((1_797_730_000, 2_400_000_000)));
        for bad in ["", "1797730000", "x 1", "1 x", "1 2 3"] {
            assert_eq!(park_mark(bad), None, "{bad:?} read as a mark");
        }
    }

    /// The park keeps the build's artifacts, never its scratch, its incremental cache or its marks.
    #[test]
    fn the_park_leaves_out_scratch_incremental_and_marks() {
        for out in ["tmp", "tmp/x.o", "tmp\\x.o", "debug/incremental/a/b", BUILDING, PARK_MARK, STAMP, CACHE_MARK, "debug/deps/a.rlib.forge-part"] {
            assert!(park_leaves_out(out), "{out} parked");
        }
        for kept in ["debug/deps/libx.rlib", "release/forge.exe", "debug/tmpfile", "debug/.fingerprint/x/y"] {
            assert!(!park_leaves_out(kept), "{kept} left out");
        }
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
        let why = stale_install(1_000, Some((1_001, "src/lib.rs"))).expect("a source written after the build: refused");
        assert!(why.contains("src/lib.rs") && why.contains("forge build --release"), "{why}");
        assert_eq!(stale_install(1_000, Some((1_000, "src/lib.rs"))), None, "same instant: the build saw it");
        assert_eq!(stale_install(1_000, Some((999, "src/lib.rs"))), None, "older source: installed");
        assert_eq!(stale_install(1_000, None), None, "no source found: installed");
    }
}

#[cfg(test)]
mod ceiling_tests {
    use super::*;

    #[test]
    fn a_build_never_starts_again_at_the_ceiling_it_just_failed_at() {
        assert_eq!(above_hit((4_400, 26_000), None), (4_400, 26_000));
        assert_eq!(above_hit((4_400, 26_000), Some(4_426)), (6_639, 26_000), "the same failure again: an endless loop");
        assert_eq!(above_hit((8_000, 26_000), Some(4_426)), (8_000, 26_000), "a floor already above stays");
        assert_eq!(above_hit((4_400, 5_000), Some(4_426)), (6_639, 6_639), "a max under the new floor rises to it");
        assert!(above_hit((1, 2), Some(u64::MAX)).0 == u64::MAX, "never an overflow");
    }

    #[test]
    fn a_ram_disk_target_is_held_beside_the_ceiling() {
        assert_eq!(beside_mb(false, Some(4_000), false, 0), 0);
        assert_eq!(beside_mb(true, None, false, 0), UNMEASURED_DISK_MB);
        assert_eq!(beside_mb(true, Some(1_500), false, 0), 3_000);
        assert_eq!(beside_mb(true, Some(10), false, 0), CEILING_FLOOR_MB);
        // The build's disk is in its own ceiling (a WSL tmpfs): R: holds only what it measured, no phantom floor.
        assert_eq!(beside_mb(true, Some(7), true, 0), 14);
        assert_eq!(beside_mb(true, None, true, 0), UNMEASURED_DISK_MB, "never measured: prudent");
    }

    /// 19/12/2026: a rebuild beside its own 2 GB target asked twice the growth of an EMPTY target (4 664 MB beside),
    /// 56 min refused with 7 GB free. What the target already holds is already taken: only the rest can come.
    #[test]
    fn a_target_already_on_the_ram_disk_is_never_reserved_twice() {
        assert_eq!(beside_mb(true, Some(2_332), false, 2_000), 664, "332 MB left to grow, twice");
        assert_eq!(beside_mb(true, Some(2_332), false, 2_200), CEILING_FLOOR_MB, "132 MB left to grow: the floor");
        assert_eq!(beside_mb(true, Some(2_332), false, 1_000), 2_664, "1 332 MB left to grow, twice");
        assert_eq!(beside_mb(true, Some(2_332), false, 9_000), CEILING_FLOOR_MB, "bigger than ever measured: the floor");
        assert_eq!(beside_mb(true, None, false, 2_000), UNMEASURED_DISK_MB, "never measured stays prudent");
        assert_eq!(beside_mb(true, Some(7), true, 5), 14, "a disk inside the ceiling is untouched");
    }

    #[test]
    fn a_crowded_need_is_provisional_and_the_first_lone_build_replaces_it() {
        let crowded = Need { per_job_mb: 18_572, whole_mb: 18_572, inside_mb: 0 };
        let lone = Need { per_job_mb: 200, whole_mb: 900, inside_mb: 0 };
        assert_eq!(next_need(None, false, crowded, true), Some((crowded, true)), "nothing known: kept, provisional");
        assert_eq!(next_need(Some(lone), false, crowded, true), None, "a known need is never touched by a crowded build");
        assert_eq!(next_need(Some(crowded), true, lone, false), Some((lone, false)), "the lone build replaces it");
        let grown = Need { per_job_mb: 300, whole_mb: 1_024, inside_mb: 0 };
        assert_eq!(next_need(Some(grown), false, lone, false), Some((grown, false)), "a lone need still never goes down");
        assert_eq!(next_need(None, false, lone, false), Some((lone, false)));
        assert_eq!(admitted_need(Some(crowded), true, None), None, "a provisional need is admitted as unmeasured: alone");
        assert_eq!(admitted_need(Some(lone), false, None), Some(lone));
    }

    #[test]
    fn a_small_build_never_lowers_the_need() {
        let grown = Need { per_job_mb: 300, whole_mb: 1_024, inside_mb: 0 };
        let small = Need { per_job_mb: 200, whole_mb: 250, inside_mb: 0 };
        assert_eq!(measured_need(Some(grown), small), grown, "neither the whole nor the job peak goes down");
        assert_eq!(measured_need(None, small), small);
        let big = Need { per_job_mb: 900, whole_mb: 4_000, inside_mb: 0 };
        assert_eq!(measured_need(Some(grown), big), big);
    }

    #[test]
    fn ceiling_gives_headroom_and_grows_on_a_hit() {
        let n = Need { per_job_mb: 500, whole_mb: 1_500, inside_mb: 0 };
        assert_eq!(ceiling(Some(n), 1_000, 9_000), (1_000, 3_000));
        assert_eq!(ceiling(Some(n), 100, 9_000), (CEILING_FLOOR_MB, 3_000));
        assert_eq!(ceiling(Some(Need { per_job_mb: 1, whole_mb: 1, inside_mb: 0 }), 1, 9_000), (CEILING_FLOOR_MB, CEILING_FLOOR_MB));
        assert_eq!(ceiling(None, 9_000, 9_000), (UNMEASURED_JOB_MB, 9_000));
        assert_eq!(ceiling(None, 0, 0), (UNMEASURED_JOB_MB, UNMEASURED_JOB_MB));
        assert_eq!(grown_need(Some(n), 3_000, 12, None), Need { per_job_mb: 500, whole_mb: 6_000, inside_mb: 0 });
        assert_eq!(grown_need(None, 2_000, 12, None), Need { per_job_mb: UNMEASURED_JOB_MB, whole_mb: 4_000, inside_mb: 0 });
        // The next turn's ceiling is above the one it hit.
        let (_, max) = ceiling(Some(grown_need(Some(n), 3_000, 12, None)), 1_000, 99_000);
        assert!(max > 3_000);
        // 07/12: a per-job need measured too low (34 MB) grows with the hit, so the next turn buys fewer jobs.
        let low = Need { per_job_mb: 34, whole_mb: 1_404, inside_mb: 0 };
        let g = grown_need(Some(low), 702, 12, None);
        assert_eq!(g, Need { per_job_mb: 117, whole_mb: 1_404, inside_mb: 0 });
        assert_eq!(grown_need(Some(low), 702, 1, None).per_job_mb, 1_404, "one job alone failed: it needs twice the ceiling");
        assert!(matches!(admit(702, 1, Some(g), 12), Admit::Start { jobs } if jobs < 12), "fewer jobs in the same room");
    }

    /// 08/12/2026: the coquille's 2.6 GB of tmpfs, counted in each job, bought ONE job (2 min 50 s). The
    /// in-ceiling RAM disk is paid once per build, out of the jobs' share, and only in the ceiling's top.
    #[test]
    fn an_in_ceiling_ram_disk_is_paid_once_never_per_job() {
        let n = Need { per_job_mb: 800, whole_mb: 9_241, inside_mb: 2_600 };
        assert_eq!(n.reserve(1), 3_400, "one job and the disk");
        assert_eq!(n.reserve(3), 5_000, "the disk once, not three times");
        assert_eq!(n.reserve(12), 9_241, "never past the measured whole");
        assert_eq!(Need { per_job_mb: 800, whole_mb: 1_000, inside_mb: 2_600 }.reserve(4), 3_400, "never under one job and the disk");
        // 5 085 MB of room: the disk first, then 3 jobs of 800 (counted per job it would have been 1).
        assert_eq!(admit(5_085, 0, Some(n), 12), Admit::Start { jobs: 3 });
        assert_eq!(admit(5_085, 0, Some(Need { inside_mb: 0, ..n }), 12), Admit::Start { jobs: 6 });
        assert_eq!(ceiling(Some(n), n.reserve(1), 9_000), (800, 18_482), "the floor holds the jobs only, the disk is in the max");
        assert_eq!(ceiling(Some(n), n.reserve(3), 9_000).0, 2_400, "three jobs, never the disk");
        // A hit grows the jobs' share without the disk, and keeps the disk.
        assert_eq!(grown_need(Some(n), 5_000, 3, None), Need { per_job_mb: 2_466, whole_mb: 10_000, inside_mb: 2_600 });
        // A hit where the disk took 3 000 of the 5 000: the disk grows (twice it), the jobs only by their part.
        assert_eq!(grown_need(Some(n), 5_000, 3, Some(3_000)), Need { per_job_mb: 1_333, whole_mb: 10_000, inside_mb: 6_000 });
        // The first build that reports its disk replaces a per-job need measured with the disk inside it.
        let old = Need { per_job_mb: 2_531, whole_mb: 9_241, inside_mb: 0 };
        let first = Need { per_job_mb: 800, whole_mb: 5_000, inside_mb: 2_600 };
        assert_eq!(measured_need(Some(old), first), Need { per_job_mb: 800, whole_mb: 9_241, inside_mb: 2_600 });
        // Afterwards nothing goes down again, the disk neither.
        let small = Need { per_job_mb: 300, whole_mb: 1_000, inside_mb: 100 };
        assert_eq!(measured_need(Some(first), small), Need { per_job_mb: 800, whole_mb: 5_000, inside_mb: 2_600 });
        // A build without a report never lowers a known per-job need.
        assert_eq!(measured_need(Some(old), Need { per_job_mb: 10, whole_mb: 10, inside_mb: 0 }).per_job_mb, 2_531);
    }

    /// 09/12/2026, measured: a one-job `cargo test` of the coquille (need 725 / 9 241 / 2 644, zone 2 543 MB
    /// free) asked the door 725 + 2 543 + a 512 MB RAM-disk floor = 3 780 MB, refused with a browser and an
    /// editor open. Its disk lives inside its own kernel ceiling: the door is asked the jobs alone.
    #[test]
    fn a_disk_inside_the_ceiling_is_never_asked_up_front() {
        let n = bounded_by_disk(Need { per_job_mb: 725, whole_mb: 9_241, inside_mb: 2_644 }, Some(2_543));
        let (min, max) = ceiling(Some(n), n.reserve(1), 0);
        assert_eq!(min, 725, "one job, never the disk");
        assert!(max >= min + n.inside_mb, "the top still leaves the disk its room");
        assert_eq!(beside_mb(true, Some(7), true, 0), 14, "no RAM-disk floor beside a disk that is not there");
        assert_eq!(beside_mb(true, Some(7), false, 0), 512, "a real RAM-disk target keeps its floor");
        assert_eq!(min + beside_mb(true, Some(7), true, 0), 739, "the ask that fits beside a browser and an editor");
    }

    /// A WSL runner's build is read in ITS scope; anything else is counted whole.
    #[test]
    fn a_wsl_runner_names_its_scope_and_nothing_else_does() {
        let w = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(wsl_scope(&w("wsl -d archlinux -u root -- sh outils/compiler.sh"), 42), Some(("archlinux".into(), "forge-42".into())));
        assert_eq!(wsl_scope(&w("bin\\wsl.exe --distribution Ubuntu-24.04 -- sh x"), 7), Some(("Ubuntu-24.04".into(), "forge-7".into())));
        assert_eq!(wsl_scope(&w("sh outils/compiler.sh"), 1), None, "a native runner");
        assert_eq!(wsl_scope(&w("wsl -- sh x -d arch"), 1), None, "a -d after -- belongs to the command");
        assert_eq!(wsl_scope(&w("wsl -d"), 1), None);
        assert_eq!(wsl_scope(&w("wsl -d a;b -- sh"), 1), None, "never a name the ledger could not hold");
        assert_eq!(wsl_scope(&[], 1), None);
    }

    /// A full RAM disk cannot grow by its learned growth again: the next build asks only the room it has left.
    #[test]
    fn a_ram_disk_never_asks_more_than_the_room_it_has_left() {
        let n = Need { per_job_mb: 274, whole_mb: 9_241, inside_mb: 3_607 };
        // 08/12/2026 measured: 2 538 MB left in the coquille's tmpfs after a full build.
        assert_eq!(bounded_by_disk(n, Some(2_538)), Need { per_job_mb: 274, whole_mb: 8_172, inside_mb: 2_538 });
        assert_eq!(bounded_by_disk(n, Some(2_538)).reserve(1), 2_812, "the cargo test after the build: one job and the room left");
        // More room than the learned growth, or nothing reported: the need as stored (an emptied disk refills).
        assert_eq!(bounded_by_disk(n, Some(6_144)), n);
        assert_eq!(bounded_by_disk(n, None), n);
        // A full disk: the jobs alone, the whole never under one job.
        assert_eq!(bounded_by_disk(Need { per_job_mb: 500, whole_mb: 600, inside_mb: 3_000 }, Some(0)), Need { per_job_mb: 500, whole_mb: 500, inside_mb: 0 });
    }

    /// A runner's report is read whole or refused whole, and its process peak IS one job's cost.
    #[test]
    fn a_runner_report_measures_what_forge_cannot_see() {
        let r = parse_report("process-peak-mb 812\nram-disk-mb 2648\n").unwrap();
        assert_eq!(r, Report { process_peak_mb: Some(812), ram_disk_mb: Some(2_648), ram_disk_free_mb: None });
        assert_eq!(parse_report("ram-disk-free-mb 2538\n").unwrap().ram_disk_free_mb, Some(2_538));
        assert_eq!(parse_report("").unwrap(), Report::default());
        assert!(parse_report("process-peak-mb 812\nswap-mb 3\n").unwrap_err().contains("unknown report key: swap-mb"));
        assert!(parse_report("ram-disk-mb lots").unwrap_err().contains("not MB"));
        assert!(parse_report("ram-disk-mb").unwrap_err().contains("without a value"));
        // With the report: its peak, never took / jobs; the whole holds at least one job and the disk.
        let m = measured_from(7_600, 1, Some(9), 7_600, r).unwrap();
        assert_eq!(m, Need { per_job_mb: 812, whole_mb: 7_600, inside_mb: 2_648 });
        assert_eq!(measured_from(100, 1, None, 100, r).unwrap().whole_mb, 3_460);
        // Without: the larger of took / jobs and the process peak (unchanged behaviour).
        assert_eq!(measured_from(3_000, 3, Some(400), 3_000, Report::default()).unwrap().per_job_mb, 1_000);
        assert_eq!(measured_from(3_000, 3, Some(1_500), 3_000, Report::default()).unwrap().per_job_mb, 1_500);
        assert_eq!(measured_from(0, 3, None, 0, Report::default()), None, "nothing measured, nothing written");
        // A zero peak in a report is no measure.
        let zero = Report { process_peak_mb: Some(0), ram_disk_mb: None, ram_disk_free_mb: None };
        assert_eq!(measured_from(3_000, 3, None, 3_000, zero).unwrap().per_job_mb, 1_000);
    }
}

/// The line every build ends with: what it recompiled, per profile (`forge_os::rebuilt_units`). Only profiles with a
/// rebuilt unit are named; none rebuilt says so, with the units it kept.
pub fn rebuilt_line(units: &[(String, usize, usize)]) -> String {
    let named: Vec<String> = units.iter().filter(|u| u.1 > 0).map(|(p, r, t)| format!("{p} {r} of {t}")).collect();
    if named.is_empty() {
        let kept: usize = units.iter().map(|u| u.2).sum();
        return format!("rebuilt: nothing ({kept} units up to date)");
    }
    format!("rebuilt: {} units", named.join(", "))
}

/// What decides the units cargo compiles, from a build's arguments: the verb (`test` and `build --tests` compile the
/// same units: « tests »), the packages (sorted), features, profile and target. Never the output flags (`-q`) nor a
/// test filter. Two builds with the same key and no newer source must rebuild nothing.
pub fn build_key(args: &[String]) -> String {
    let mut verb = args.first().map_or("", String::as_str).to_string();
    let (mut packages, mut rest) = (Vec::new(), Vec::new());
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        let value = args.get(i + 1).cloned().unwrap_or_default();
        match a {
            "--" => break,
            "-p" | "--package" => {
                packages.push(value);
                i += 1;
            }
            "--features" | "-F" | "--profile" | "--target" => {
                rest.push(format!("{a} {value}"));
                i += 1;
            }
            "--tests" if verb == "build" => verb = "test".into(),
            "--release" | "--workspace" | "--all" | "--all-features" | "--no-default-features" | "--lib" | "--bins" | "--all-targets" | "--tests" => rest.push(a.to_string()),
            _ => {}
        }
        i += 1;
    }
    if verb == "test" {
        verb = "tests".into();
    }
    packages.sort();
    packages.dedup();
    rest.sort();
    let p = packages.iter().map(|x| format!("-p {x}")).collect::<Vec<_>>();
    [vec![verb], p, rest].concat().join(" ")
}

/// A build that rebuilt units although no source is newer than at the last build's start (operator 2026-12-20:
/// « prove we lose no time, and that it never comes back »). `prev` = the last build's key and newest source time.
/// Same key: something outside the sources changed (environment, toolchain, flags): an alarm. Another key: the
/// arguments moved (a different `-p` set unifies features differently and recompiles): said with both.
pub fn rebuild_without_change(prev: Option<(&str, u128)>, key: &str, newest: u128, rebuilt: usize) -> Option<String> {
    let (was, at) = prev?;
    if rebuilt == 0 || newest > at {
        return None;
    }
    Some(if was == key {
        format!("REBUILT WITHOUT A CHANGE: {rebuilt} unit(s) with no newer source and the same arguments (`{key}`): something outside the sources changed (environment, toolchain, flags)")
    } else {
        format!("rebuilt without a source change: {rebuilt} unit(s) because the arguments moved from `{was}` to `{key}` (build and test with the same -p set, features and profile)")
    })
}

#[cfg(test)]
mod waste_tests {
    use super::*;

    fn a(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn a_build_key_keeps_what_decides_the_units_and_nothing_else() {
        assert_eq!(build_key(&a("build --tests -q -p b -p a")), build_key(&a("test -p a -p b one_test")), "same units: a test run after its build");
        assert_eq!(build_key(&a("test -q -p a -- --nocapture")), "tests -p a");
        assert_ne!(build_key(&a("build -p a")), build_key(&a("build --tests -p a")));
        assert_ne!(build_key(&a("build -p a")), build_key(&a("build -p a --release")));
        assert_ne!(build_key(&a("test -p a")), build_key(&a("test -p a -p b")), "another package set unifies features otherwise");
        assert_eq!(build_key(&a("build --features x -p a")), "build -p a --features x");
    }

    #[test]
    fn a_rebuild_with_no_newer_source_is_said_with_its_cause() {
        assert_eq!(rebuild_without_change(None, "tests -p a", 5, 3), None, "no last build: nothing to compare");
        assert_eq!(rebuild_without_change(Some(("tests -p a", 5)), "tests -p a", 5, 0), None, "nothing rebuilt");
        assert_eq!(rebuild_without_change(Some(("tests -p a", 5)), "tests -p a", 6, 3), None, "a newer source: rebuilding is due");
        assert!(rebuild_without_change(Some(("tests -p a", 5)), "tests -p a", 5, 3).unwrap().starts_with("REBUILT WITHOUT A CHANGE: 3 unit(s)"));
        let moved = rebuild_without_change(Some(("tests -p a -p b", 5)), "tests -p a", 5, 2).unwrap();
        assert!(moved.contains("`tests -p a -p b` to `tests -p a`"), "{moved}");
    }
}

#[cfg(test)]
mod tests {
    use super::rebuilt_line;

    #[test]
    fn the_rebuilt_line_names_only_profiles_that_rebuilt() {
        let u = |p: &str, r, t| (p.to_string(), r, t);
        assert_eq!(rebuilt_line(&[u("debug", 3, 120), u("release", 0, 80)]), "rebuilt: debug 3 of 120 units");
        assert_eq!(rebuilt_line(&[u("debug", 0, 120), u("release", 0, 80)]), "rebuilt: nothing (200 units up to date)");
        assert_eq!(rebuilt_line(&[]), "rebuilt: nothing (0 units up to date)");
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

/// What the park writes and evicts, proven against a brute force on thousands of drawn cases (operator 2026-12-20:
/// « never a regression on lost time »): the park never rewrites a file it already holds (lost SSD writes and a
/// full recompile), never misses one that changed, and evicts the fewest, oldest-first. Seen red: `sync_plan`
/// comparing the size alone (a file rewritten with the same size kept stale in the park).
#[cfg(test)]
mod park_brute_force_tests {
    use super::*;

    /// A fixed-seed generator (no crate): the same cases at every run.
    struct Gen(u64);
    impl Gen {
        fn next(&mut self, below: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) % below.max(1)
        }
    }

    /// A listing with unique paths, drawn from a small universe so both sides share paths often.
    fn listing(g: &mut Gen) -> Vec<Listed> {
        (0..g.next(8)).map(|i| (format!("d/f{}", i * 3 + g.next(3)), g.next(3), u128::from(g.next(3)))).fold(Vec::new(), |mut v, e| {
            if !v.iter().any(|(p, _, _)| *p == e.0) {
                v.push(e);
            }
            v
        })
    }

    /// The oracle, written the other way round: for each file, scan the whole other side.
    fn sync_oracle(from: &[Listed], to: &[Listed]) -> (Vec<String>, Vec<String>) {
        let copy = from.iter().filter(|f| !to.iter().any(|t| t == *f)).map(|f| f.0.clone()).collect();
        let delete = to.iter().filter(|t| !from.iter().any(|f| f.0 == t.0)).map(|t| t.0.clone()).collect();
        (copy, delete)
    }

    #[test]
    fn the_park_writes_exactly_what_differs_on_twenty_thousand_drawn_cases() {
        let mut g = Gen(20_261_220);
        let (mut none, mut some) = (0, 0);
        for _ in 0..20_000 {
            let (from, to) = (listing(&mut g), listing(&mut g));
            let got = sync_plan(&from, &to);
            assert_eq!(got, sync_oracle(&from, &to), "from {from:?} to {to:?}");
            if got.0.is_empty() { none += 1 } else { some += 1 }
        }
        assert!(none > 1_000 && some > 1_000, "both answers drawn often: {none} nothing to write, {some} something");
    }

    /// The oracle: the SMALLEST k such that removing the k oldest (never `keep`) fits the cap; all of them if none fits.
    fn trim_oracle(parked: &[Parked], max_mb: u64, keep: &str) -> Vec<String> {
        let mut order: Vec<&Parked> = parked.iter().filter(|p| p.name != keep).collect();
        order.sort_by(|a, b| (a.parked_at, &a.name).cmp(&(b.parked_at, &b.name)));
        let total: u64 = parked.iter().map(|p| p.bytes).sum();
        let cap = max_mb * 1024 * 1024;
        (0..=order.len())
            .find(|&k| total - order[..k].iter().map(|p| p.bytes).sum::<u64>() <= cap)
            .map_or_else(|| order.iter().map(|p| p.name.clone()).collect(), |k| order[..k].iter().map(|p| p.name.clone()).collect())
    }

    #[test]
    fn the_park_evicts_the_fewest_oldest_first_on_twenty_thousand_drawn_cases() {
        let mut g = Gen(1_220);
        let (mut none, mut some) = (0, 0);
        for _ in 0..20_000 {
            let parked: Vec<Parked> = (0..g.next(6)).map(|i| Parked { name: format!("p{i}"), bytes: g.next(4) * 1024 * 1024, parked_at: g.next(5) }).collect();
            let (max_mb, keep) = (g.next(10), format!("p{}", g.next(6)));
            let got = park_trim(parked.clone(), max_mb, &keep);
            assert_eq!(got, trim_oracle(&parked, max_mb, &keep), "{parked:?} cap {max_mb} keep {keep}");
            if got.is_empty() { none += 1 } else { some += 1 }
        }
        assert!(none > 1_000 && some > 1_000, "both answers drawn often: {none} kept all, {some} evicted");
    }

    #[test]
    fn a_mirror_is_refreshed_once_and_a_stale_one_after_it_fails_the_install() {
        let m = parse_mirrors("# service copy\nservice copy/forge | powershell -File refresh.ps1 -Fast\n\n").unwrap();
        assert_eq!(m, vec![Mirror { folder: "service copy/forge".into(), program: "powershell".into(), args: vec!["-File".into(), "refresh.ps1".into(), "-Fast".into()] }]);
        assert!(parse_mirrors("service/forge\n").unwrap_err().contains(":1:"), "a mirror without its refresh command is refused");
        assert!(parse_mirrors("service | \n").is_err());
        assert!(parse_mirrors(" | refresh\n").is_err());
        assert_eq!(mirror_step(false, false, false), None, "a mirror that does not keep this binary is left alone");
        assert_eq!(mirror_step(true, true, false), None, "already the same bytes: nothing to do");
        assert_eq!(mirror_step(true, false, false), Some(true), "different: refresh it");
        assert_eq!(mirror_step(true, false, true), Some(false), "still different after its refresh: the install fails");
    }
}
