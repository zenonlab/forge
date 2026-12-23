//! What a build needs of this machine: measured, grown, admitted, and what the runner reports of it.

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
    /// 🛑 A whole that does not even hold its own RAM disk is no measure of the jobs (both are guesses made at a ceiling,
    /// `grown_need`): it caps nothing, each job counts its measured cost. 2026-12-23: it capped 12 jobs at ONE job's
    /// memory; they shared 2 GB, reading their own files back for 4 minutes with 6.5 GB free.
    pub fn reserve(self, jobs: u32) -> u64 {
        let asked = self.per_job_mb.saturating_mul(u64::from(jobs.max(1))).saturating_add(self.inside_mb);
        if self.whole_mb <= self.inside_mb {
            return asked;
        }
        let least = self.per_job_mb.saturating_add(self.inside_mb);
        asked.min(self.whole_mb.max(least))
    }
}

/// The need as the NEXT build can really use it: its in-ceiling RAM disk can never grow by more than the room
/// that disk had left after the last successful build (`free_mb`, reported by the runner: a tmpfs is capped by its
/// own size, so pages beyond it cannot exist). The whole is left as it is: it only caps the jobs (`reserve`).
/// 🛑 NEVER take the cut off the whole: the disk's figure may be a guess (doubled at a ceiling, 19 844 MB for a whole of
/// 13 438), so what is left says nothing of the jobs. 2026-12-23: twelve jobs were given the memory of one.
/// ⚠️ The STORED need is never lowered by this (measured_need keeps the biggest growth: an emptied disk refills).
/// Paid 08/12/2026: a `cargo test` right after a full build asked its 3 607 MB of tmpfs growth again while that
/// tmpfs, already full of the build, had 2 538 MB left: refused by the memory door three benches in a row.
pub fn bounded_by_disk(need: Need, free_mb: Option<u64>) -> Need {
    match free_mb {
        Some(free) if free < need.inside_mb => {
            Need { whole_mb: need.whole_mb.max(need.per_job_mb.saturating_add(free)), inside_mb: free, ..need }
        }
        _ => need,
    }
}

/// What the next build may write to its in-ceiling RAM disk, as its admission counts it: never more than the room left
/// there (`free_mb`), and twice what the LAST successful build wrote (`wrote_mb`, a margin under it), since the next one
/// is most often the same kind. 🛑 2026-12-23: the biggest growth ever was set aside at every build; an edit that wrote
/// 31 MB left 1 job of the 7 that fitted. Wrong (a full rebuild after an edit) = stopped at its ceiling, `wrote_mb`
/// forgotten, started again counting the whole disk: a turn, never a failure.
pub fn disk_ahead(free_mb: Option<u64>, wrote_mb: Option<u64>) -> Option<u64> {
    let likely = wrote_mb.map(|w| w.saturating_mul(2).max(DISK_MARGIN_MB));
    free_mb.into_iter().chain(likely).min()
}

/// The least RAM disk counted for a build that wrote nearly nothing last time (MB).
pub const DISK_MARGIN_MB: u64 = 256;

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

/// The jobs this build would get with the whole machine free (`ram_mb` = all its RAM): what a grant is compared with in
/// the caller's wait report. ⚠️ NEVER every core: a build whose memory never fits them all is not short, it is itself.
pub fn idle_jobs(ram_mb: u64, reserve_mb: u64, need: Option<Need>, cores: u32) -> u32 {
    match admit(room(ram_mb, reserve_mb, 0, 0), 0, need, cores) {
        Admit::Start { jobs } => jobs,
        Admit::Wait => 1,
    }
}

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

/// The range of a build that must first READ BACK what a door job it `needs` held (`read_back_mb`, `None` = nothing to
/// read back): that weight is KNOWN and written before cargo starts, so it is in the floor, above the jobs' part (one
/// unmeasured job at least, what the runner keeps for cargo). 🛑 2026-12-23: a zone given back weighed 3 906 MB, the floor
/// held the jobs alone (2 886 MB), the door gave that floor: stopped before any work, started again. Never the GUESS of what a
/// build will write (`ceiling`): that one stays out of the floor.
pub fn with_read_back((min_mb, max_mb): (u64, u64), read_back_mb: Option<u64>) -> (u64, u64) {
    let Some(back) = read_back_mb.filter(|b| *b > 0) else { return (min_mb, max_mb) };
    let min = back.saturating_add(min_mb.max(UNMEASURED_JOB_MB));
    (min, max_mb.max(min))
}

/// The range asked again after a build failed AT `hit_mb` (this run): its floor is half as much again as the
/// ceiling that failed, never at or under it. 🛑 2026-12-20: the coquille failed 8 times in a row at ~4.4 GB, its
/// need « grown » to 13 GB, because the floor (its jobs only, never its RAM disk: 09/12) fell back under the
/// ceiling that had just failed and the door gave that floor again: an endless loop of the same failure. Now the
/// door gives more or the build waits for it (a bounded wait: wait-limit-s).
/// `hit` = `(ceiling, jobs)` of the turn that failed. With FEWER jobs than it had (`jobs`), the same ceiling is another
/// attempt, not the same failure: its floor is that ceiling alone, which the door has just granted. Jobs only go down
/// that way, so it ends; asking more there would wait for room a small machine never has (2026-12-23).
pub fn above_hit((min_mb, max_mb): (u64, u64), hit: Option<(u64, u32)>, jobs: u32) -> (u64, u64) {
    let Some((h, had)) = hit else { return (min_mb, max_mb) };
    let min = min_mb.max(if jobs < had { h } else { h.saturating_add(h / 2) });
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

/// The stored need with its GUESS taken out: `measured_job_mb` = the biggest job a successful lone build ever measured
/// (`None`: never). A build stopped at its ceiling DOUBLES its per-job need (`grown_need`), a guess that must only last
/// until a build succeeds: the turn that follows the stop runs again the very units that were in flight, so its biggest
/// process IS the cost of one job. 🛑 2026-12-23: kept as a measure, such a guess read 3 858 MB a job for a compiler of
/// about 600: that project built on ONE job of twelve for days, and nothing could ever lower it. The whole and the RAM
/// disk keep theirs (a ceiling too high costs nothing, too low costs a turn).
pub fn settled_need(stored: Option<Need>, measured_job_mb: Option<u64>) -> Option<Need> {
    stored.map(|n| Need { per_job_mb: measured_job_mb.unwrap_or(0), ..n })
}

/// The need the door ADMITS with: a provisional (crowded) need is no measure, so the build runs as an unmeasured
/// one (alone, `None`); otherwise the stored need bounded by its RAM disk's room (`bounded_by_disk`).
pub fn admitted_need(stored: Option<Need>, provisional: bool, disk_free_mb: Option<u64>) -> Option<Need> {
    if provisional {
        return None;
    }
    stored.map(|n| bounded_by_disk(n, disk_free_mb))
}

/// Whether a build with nothing to recompile (`nothing_to_rebuild`) asks its IDLE need: only a measured one, and only when
/// it is smaller than the full need (`full` = `None`: never measured, the idle need is then the only measure there is).
pub fn idle_applies(idle: Option<Need>, full: Option<Need>) -> bool {
    idle.is_some_and(|i| full.is_none_or(|f| i.whole_mb < f.whole_mb))
}

/// The idle need after a build that ran under it was stopped AT its ceiling; `None` = left as it is. It grows like any
/// need (`grown_need`: a test run may take more than the last one), EXCEPT when its RAM disk had to be filled again
/// (`disk_at_hit_mb` above what an idle build writes): the guess was wrong, not the measure. 🛑 The FULL need is never
/// touched by such a stop: it was not the ceiling that failed.
pub fn idle_after_hit(idle: Option<Need>, ceiling_mb: u64, jobs: u32, disk_at_hit_mb: Option<u64>) -> Option<Need> {
    let known = idle?;
    if disk_at_hit_mb.is_some_and(|d| d > known.inside_mb) {
        return None;
    }
    Some(grown_need(idle, ceiling_mb, jobs, disk_at_hit_mb))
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
    /// `rebuilt-units`: how many units cargo recompiled there (a count, not MB): 0 = the build had nothing to do.
    pub rebuilt_units: Option<u64>,
}

/// The biggest job a build MEASURED, kept as the floor a later guess ends at (`settled_need`): only when the build says
/// what it rebuilt (an empty pass measures ~100 MB) and ran alone (a provisional need counts its neighbours).
pub fn job_measured(says_what_it_rebuilt: bool, provisional: bool, need: Need) -> Option<u64> {
    (says_what_it_rebuilt && !provisional).then_some(need.per_job_mb)
}

/// What a build wrote to its runner's RAM disk, kept for the next one (`disk_ahead`): only a build that SUCCEEDED and SAID
/// it; a failed one wrote a fraction, a silent one nothing known.
pub fn disk_written(code: i32, said: Report) -> Option<u64> {
    (code == 0).then_some(said.ram_disk_mb).flatten()
}

/// Reads a runner's report. ⚠️ An unknown key or a value that is not a number REFUSES the whole report (named):
/// a half-read report would measure a need from a guess.
pub fn parse_report(text: &str) -> Result<Report, String> {
    let mut r = Report::default();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (key, value) = line.split_once(' ').ok_or_else(|| format!("report line without a value: {line}"))?;
        let mb: u64 = value.trim().parse().map_err(|_| format!("report value is not a whole number (MB, or units): {line}"))?;
        match key {
            "process-peak-mb" => r.process_peak_mb = Some(mb),
            "ram-disk-mb" => r.ram_disk_mb = Some(mb),
            "ram-disk-free-mb" => r.ram_disk_free_mb = Some(mb),
            "rebuilt-units" => r.rebuilt_units = Some(mb),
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

/// The jobs to ask for when the door still refuses after make-room: the MOST below `jobs` that `fits` (the door
/// would grant that many now), 1 when none does (then the build waits at the door: a lone one-job build is the
/// least it can be), `None` at one job.
/// ⚠️ NEVER a blind halving: 8 jobs refused for 228 MB were halved to 4 while 7 fitted, and a full rebuild took
/// 56.8 s where its critical path is 23.8 s (2026-12-08). `fits` is asked from the top down, so it is asked at most
/// `jobs - 1` times.
pub fn fewer_jobs(jobs: u32, fits: impl Fn(u32) -> bool) -> Option<u32> {
    (jobs > 1).then(|| (1..jobs).rev().find(|&j| fits(j)).unwrap_or(1))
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

#[cfg(test)]
mod ceiling_tests {
    use super::*;
    use crate::wsl_scope;

    /// Sabotages: compared with every core, with the memory left, the reserve forgotten.
    #[test]
    fn a_grant_is_compared_with_what_the_whole_machine_would_give() {
        let need = |per_job_mb, whole_mb| Some(Need { per_job_mb, whole_mb, inside_mb: 0 });
        assert_eq!(idle_jobs(32_000, 3_000, need(700, 5_000), 12), 12, "its whole peak fits: every core");
        assert_eq!(idle_jobs(32_000, 4_000, need(4_000, 48_000), 12), 7, "its memory never fits twelve: not a shortage");
        assert_eq!(idle_jobs(8_192, 1_024, None, 12), 7, "never measured: its assumed cost");
        assert_eq!(idle_jobs(2_000, 3_000, need(700, 5_000), 12), 1, "a machine smaller than its reserve still builds");
    }

    #[test]
    fn a_build_never_starts_again_at_the_ceiling_it_just_failed_at() {
        assert_eq!(above_hit((4_400, 26_000), None, 1), (4_400, 26_000));
        assert_eq!(above_hit((4_400, 26_000), Some((4_426, 1)), 1), (6_639, 26_000), "the same failure again: an endless loop");
        assert_eq!(above_hit((8_000, 26_000), Some((4_426, 1)), 1), (8_000, 26_000), "a floor already above stays");
        assert_eq!(above_hit((4_400, 5_000), Some((4_426, 1)), 1), (6_639, 6_639), "a max under the new floor rises to it");
        assert!(above_hit((1, 2), Some((u64::MAX, 1)), 1).0 == u64::MAX, "never an overflow");
    }

    #[test]
    fn what_must_be_read_back_is_in_the_floor_above_the_jobs() {
        assert_eq!(with_read_back((2_886, 26_876), None), (2_886, 26_876), "nothing to read back: unchanged");
        assert_eq!(with_read_back((2_886, 26_876), Some(0)), (2_886, 26_876));
        assert_eq!(with_read_back((2_886, 26_876), Some(3_906)), (6_792, 26_876), "the zone, then the jobs");
        assert_eq!(with_read_back((721, 26_876), Some(3_906)), (4_930, 26_876), "one job: cargo still has its margin");
        assert_eq!(with_read_back((721, 1_442), Some(3_906)), (4_930, 4_930), "a max under the floor rises to it");
        assert_eq!(with_read_back((1, 2), Some(u64::MAX)).0, u64::MAX, "never an overflow");
    }

    /// Fewer jobs at the same ceiling is another attempt: asked there, never above what the machine just had.
    #[test]
    fn a_stopped_build_with_fewer_jobs_asks_the_same_ceiling_again() {
        assert_eq!(above_hit((417, 9_000), Some((3_320, 7)), 1), (3_320, 9_000));
        assert_eq!(above_hit((417, 9_000), Some((3_320, 7)), 7), (4_980, 9_000), "as many jobs: the same failure");
        assert_eq!(above_hit((417, 9_000), Some((3_320, 7)), 8), (4_980, 9_000));
        assert_eq!(above_hit((4_000, 9_000), Some((3_320, 7)), 1), (4_000, 9_000), "its own floor stays");
    }

    /// 2026-12-23, the coquille: 3 320 MB of room, 417 MB a job. Its biggest disk growth ever set aside = 1 job; what its
    /// last build wrote = 7. A full rebuild last time, or nothing known, still counts the whole disk.
    #[test]
    fn a_build_sets_aside_the_disk_its_last_one_wrote_never_the_biggest_ever() {
        let stored = Need { per_job_mb: 417, whole_mb: 13_438, inside_mb: 8_958 };
        let jobs = |wrote| admit(3_320, 0, admitted_need(Some(stored), false, disk_ahead(Some(2_529), wrote)), 12);
        assert_eq!(jobs(Some(31)), Admit::Start { jobs: 7 });
        assert_eq!(jobs(None), Admit::Start { jobs: 1 }, "nothing known: the room left there");
        assert_eq!(jobs(Some(2_600)), Admit::Start { jobs: 1 }, "never more than the room left there");
        assert_eq!(disk_ahead(None, Some(400)), Some(800));
        assert_eq!(disk_ahead(None, None), None);
    }

    #[test]
    fn a_job_is_measured_only_by_a_lone_build_that_says_what_it_rebuilt() {
        let need = Need { per_job_mb: 608, whole_mb: 2_000, inside_mb: 0 };
        assert_eq!(job_measured(true, false, need), Some(608));
        assert_eq!(job_measured(false, false, need), None, "nothing says it was not an empty pass");
        assert_eq!(job_measured(true, true, need), None, "its neighbours are counted in it");
        assert_eq!(job_measured(false, true, need), None);
    }

    #[test]
    fn only_a_successful_build_that_said_it_keeps_what_it_wrote() {
        let said = |mb| Report { ram_disk_mb: mb, ..Default::default() };
        assert_eq!(disk_written(0, said(Some(31))), Some(31));
        assert_eq!(disk_written(12, said(Some(31))), None, "a failed build wrote a fraction");
        assert_eq!(disk_written(0, said(None)), None, "a silent runner measured nothing");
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

    /// 2026-12-23: 3 858 MB a job, a guess doubled after a stop, bought one job of twelve for days.
    #[test]
    fn a_guess_made_at_a_ceiling_is_replaced_by_the_first_measure() {
        let known = Need { per_job_mb: 600, whole_mb: 3_000, inside_mb: 100 };
        let guess = grown_need(Some(known), 4_000, 1, None);
        assert_eq!(guess.per_job_mb, 7_900, "one job stopped at the ceiling: doubled");
        let m = |per_job_mb| Need { per_job_mb, whole_mb: 1_000, inside_mb: 0 };
        let after = |job| next_need(settled_need(Some(guess), Some(600)), false, m(job), false).unwrap().0;
        assert_eq!(after(812), Need { per_job_mb: 812, ..guess }, "the measure, the whole and the disk kept");
        assert_eq!(after(40).per_job_mb, 600, "a small build never goes under what was measured before");
        assert_eq!(next_need(settled_need(Some(guess), None), false, m(812), false).unwrap().0.per_job_mb, 812, "never measured: this one");
        assert_eq!(settled_need(None, Some(600)), None);
    }

    /// 2026-12-22: a `forge test` of binaries already built asked a whole compilation's memory.
    #[test]
    fn an_idle_need_is_asked_only_when_measured_and_smaller() {
        let n = |whole_mb| Need { per_job_mb: 100, whole_mb, inside_mb: 0 };
        assert!(idle_applies(Some(n(300)), Some(n(4_000))));
        assert!(idle_applies(Some(n(300)), None), "the full need was never measured");
        assert!(!idle_applies(Some(n(4_000)), Some(n(4_000))), "no gain");
        assert!(!idle_applies(None, Some(n(4_000))), "never measured idle");
        // Stopped at its ceiling: it grows, unless its RAM disk had to be filled again.
        let idle = Need { per_job_mb: 100, whole_mb: 300, inside_mb: 50 };
        assert_eq!(idle_after_hit(Some(idle), 512, 2, None), Some(grown_need(Some(idle), 512, 2, None)));
        assert_eq!(idle_after_hit(Some(idle), 512, 2, Some(50)), Some(grown_need(Some(idle), 512, 2, Some(50))));
        assert_eq!(idle_after_hit(Some(idle), 512, 2, Some(51)), None, "a disk filled again measures no idle build");
        assert_eq!(idle_after_hit(None, 512, 2, None), None);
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
        assert_eq!(Need { per_job_mb: 800, whole_mb: 1_000, inside_mb: 2_600 }.reserve(4), 5_800, "a whole under its own disk is no measure: each job counts (2026-12-23)");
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
        assert_eq!(bounded_by_disk(n, Some(2_538)), Need { per_job_mb: 274, whole_mb: 9_241, inside_mb: 2_538 });
        assert_eq!(bounded_by_disk(n, Some(2_538)).reserve(1), 2_812, "the cargo test after the build: one job and the room left");
        // More room than the learned growth, or nothing reported: the need as stored (an emptied disk refills).
        assert_eq!(bounded_by_disk(n, Some(6_144)), n);
        assert_eq!(bounded_by_disk(n, None), n);
        // A full disk: the jobs alone, the whole never under one job.
        assert_eq!(bounded_by_disk(Need { per_job_mb: 500, whole_mb: 600, inside_mb: 3_000 }, Some(0)), Need { per_job_mb: 500, whole_mb: 600, inside_mb: 0 });
        assert_eq!(bounded_by_disk(Need { per_job_mb: 500, whole_mb: 600, inside_mb: 3_000 }, Some(200)).whole_mb, 700);
    }

    /// 2026-12-23, the coquille's own figures: twelve jobs reserved ONE job's memory (2 960 MB), the door gave the build
    /// 2 GB beside its zone, and the compilers read their own files back for minutes with 6.5 GB free.
    #[test]
    fn every_job_is_given_the_memory_one_job_was_measured_to_take() {
        let stored = Need { per_job_mb: 721, whole_mb: 13_438, inside_mb: 19_844 };
        let now = admitted_need(Some(stored), false, disk_ahead(Some(2_239), None)).unwrap();
        assert_eq!(now.reserve(12), 12 * 721 + 2_239);
        assert_eq!(ceiling(Some(now), now.reserve(6), 0).0, 6 * 721, "what the door must give cargo at least");
        assert_eq!(admit(7_191, 0, Some(now), 12), Admit::Start { jobs: 6 }, "as many jobs as the room holds");
        assert_eq!(stored.reserve(2), 2 * 721 + 19_844, "a whole under its own disk caps nothing");
        assert_eq!(Need { per_job_mb: 500, whole_mb: 3_000, inside_mb: 3_000 }.reserve(2), 4_000);
        let measured = Need { per_job_mb: 500, whole_mb: 4_000, inside_mb: 1_000 };
        assert_eq!((measured.reserve(2), measured.reserve(12)), (2_000, 4_000), "a measured peak still caps");
        assert_eq!(Need { per_job_mb: 500, whole_mb: 1_100, inside_mb: 1_000 }.reserve(12), 1_500, "one job at least");
    }

    /// A runner's report is read whole or refused whole, and its process peak IS one job's cost.
    #[test]
    fn a_runner_report_measures_what_forge_cannot_see() {
        let r = parse_report("process-peak-mb 812\nram-disk-mb 2648\n").unwrap();
        assert_eq!(r, Report { process_peak_mb: Some(812), ram_disk_mb: Some(2_648), ram_disk_free_mb: None, rebuilt_units: None });
        assert_eq!(parse_report("ram-disk-free-mb 2538\n").unwrap().ram_disk_free_mb, Some(2_538));
        assert_eq!(parse_report("").unwrap(), Report::default());
        assert!(parse_report("process-peak-mb 812\nswap-mb 3\n").unwrap_err().contains("unknown report key: swap-mb"));
        assert!(parse_report("ram-disk-mb lots").unwrap_err().contains("not a whole number"));
        assert_eq!(parse_report("rebuilt-units 0\n").unwrap().rebuilt_units, Some(0));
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
        let zero = Report { process_peak_mb: Some(0), ram_disk_mb: None, ram_disk_free_mb: None, rebuilt_units: None };
        assert_eq!(measured_from(3_000, 3, None, 3_000, zero).unwrap().per_job_mb, 1_000);
    }
}
