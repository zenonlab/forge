//! The ONE arbiter of the machine: who builds now, with how many jobs, and the only wait at the memory door.
use super::*;

/// A build admitted by the arbiter: its place (released when dropped or at death), its cargo jobs, RAM
/// available when it started, and whether it started alone.
pub(crate) struct Admitted {
    pub(crate) place: forge_os::Place,
    pub(crate) jobs: u32,
    pub(crate) start_ram: Option<u64>,
    pub(crate) alone: bool,
    /// The memory ceiling asked of the door, (min, max) MB (forge_decide::ceiling).
    pub(crate) ceiling: (u64, u64),
    /// What the arbiter reserved for it (MB): written back on its place once the door admits it (`door_wait`).
    pub(crate) reserved: u64,
}

/// THE TRINITY, rule 3 (2026-12-20): the ONE way a build waits at the memory door. While it waits its place reserves
/// NOTHING and counts as no build running, so any other build, measured or not, starts beside it (paid 2026-12-07, 12-19, 12-20: a waiting build kept up to 5 590 MB
/// reserved 18 min, 45 min, 39 min, every other build waited behind it with no cargo running). Once admitted, three
/// earlier decisions are kept, each by name (read from their commits before this change):
/// - 18bb2c0 « the youngest gives way »: `started` becomes the moment it really starts, never when it queued;
/// - 12/12 crowded need: `alone` is read AGAIN, so a build that others joined while it waited measures « crowded »
///   (provisional), never a false lone need written as a floor;
/// - 18bb2c0 `still_reserved`: its reservation and the RAM left are written back as of now.
/// ⚠️ NEVER call `forge_os::start` with `wait: true` anywhere else (test `a_build_waits_at_the_door_only_through_door_wait`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn door_wait(s: &Settings, adm: &mut Admitted, job: &str, beside: u64, needs: &[&str], program: &str, args: &[String], work: &Path, env: &[(&str, String)], wsl_unit: Option<&str>, waited: &mut Duration) -> Result<(std::process::Child, forge_os::TreeGuard), String> {
    adm.place.waits(&s.lock);
    let at_door = Instant::now();
    let r = forge_os::start(job, adm.ceiling, beside, s.priority, true, adm.jobs, needs, program, args, work, env, wsl_unit);
    *waited += at_door.elapsed();
    let ram = forge_os::memory_left(forge_os::reading(work));
    adm.place.started = forge_os::now_ms();
    adm.place.runs(&s.lock, adm.reserved, ram.unwrap_or(0), adm.jobs)?;
    adm.start_ram = ram;
    adm.alone = forge_os::building(forge_os::running(&s.lock, Some(adm.place.index))).is_empty();
    r
}

/// What the running builds reserved and have not taken yet (MB): each is deemed to have taken what RAM fell
/// since it started (an estimate; the pressure watch corrects any error by making the youngest give way).
pub(crate) fn still_reserved(run: &[forge_os::Running], ram: u64) -> u64 {
    run.iter().map(|r| r.reserved_mb.saturating_sub(r.start_ram_mb.saturating_sub(ram))).sum()
}

/// The ONE arbiter of the machine: under the machine lock (held only for the decision, a few ms), reads RAM
/// available and the running builds, and admits this build with as many jobs as fit (`cap` at most), or
/// waits for ANY running build to end (`forge_os::PlaceWatch`): the kernel wakes the waiter, never a timer.
/// `project` = the name of the need it asks (`forge_os::idle_name` when it has nothing to recompile).
/// ⚠️ NEVER decide outside the machine lock: two builds reading the same free RAM would both take it.
pub(crate) fn admission(lock: &str, project: Option<&str>, reserve_mb: u64, dir: &Path, cap: u32) -> Result<Admitted, String> {
    let cores = u32::try_from(forge_os::places()).unwrap_or(u32::MAX);
    let mut told = false;
    let mut declared: Option<forge_os::admit::Waiting> = None;
    // THE TRINITY, rule 3: this wait has the machine's ONE limit (the door's `wait-limit-s`), never its own.
    let (began, limit_s) = (Instant::now(), forge_os::wait_limit_s());
    let mut watch = forge_os::PlaceWatch::new(lock);
    loop {
        let arbiter = forge_os::lock(lock)?;
        let ram = forge_os::memory_left(forge_os::reading(dir));
        let run = forge_os::running(lock, None);
        // Who waits at the memory door runs nothing: never waited for, never « beside » a measure.
        let busy = forge_os::building(run.clone()).len();
        let need = ram.and(project.and_then(forge_os::need_now));
        let room = ram.map_or(0, |r| forge_decide::room(r, reserve_mb, still_reserved(&run, r), forge_os::door_promised_mb()));
        if let forge_decide::Admit::Start { jobs } = forge_decide::admit(room, busy, need, cores) {
            let jobs = jobs.min(cap.max(1));
            // Unmeasured: it reserves ALL the room (nothing starts beside it until it is measured).
            let reserved = need.map_or(room, |n| n.reserve(jobs));
            if let Some(place) = forge_os::take_place(lock, reserved, ram.unwrap_or(0), jobs)? {
                drop(arbiter);
                return Ok(Admitted { place, jobs, start_ram: ram, alone: busy == 0, ceiling: forge_decide::ceiling(need, reserved, room), reserved });
            }
        }
        drop(arbiter);
        if run.is_empty() {
            continue;
        }
        if !told {
            // 🛑 This wait is declared in the caller's wait report (admit's ONE writer, closed when this function
            // returns): a bench takes it off its limit (2026-12-20: a bench step cut at 60 s, its build green).
            declared.get_or_insert_with(|| forge_os::admit::waiting("arbiter"));
            say(&format!("waiting for room: {busy} build(s) running, {room} MB free beside them, this build needs {}", need.map_or("an unmeasured amount".into(), |n| format!("{} MB a job, {} MB at most", n.per_job_mb, n.whole_mb))));
            told = true;
        }
        // ⚠️ NEVER `wait_place` here (no limit): the waiter gives up, holding nothing (no place taken yet).
        let left = Duration::from_millis(forge_os::until_limit_ms(limit_s, began.elapsed().as_millis()));
        if !watch.wait_any_within(&run, left)? {
            return Err(format!("{}{} s of waiting for room (wait-limit-s: never an endless wait): {busy} build(s) running, {room} MB free beside them", forge_os::GAVE_UP, began.elapsed().as_secs()));
        }
    }
}

/// Says in the caller's wait report that this build runs with fewer jobs than this machine gives it when free (admit is
/// the report's ONE writer): a bench that cuts it blames the machine, not the code (2026-12-20: 1 job of 7, cut, RED).
pub(crate) fn say_short_grant(jobs: u32, project: &str) {
    let Some((ram, _, _)) = forge_os::admit::machine_memory() else { return };
    let cores = u32::try_from(forge_os::places()).unwrap_or(u32::MAX);
    forge_os::admit::granted_cores(jobs, forge_decide::idle_jobs(ram, forge_os::ram_floor_mb(), forge_os::need_now(project), cores));
}

/// This build's hold on its own directory, for its whole life: at once when free, else a wait SAID, declared in the
/// caller's wait report and bounded by the machine's one limit (THE TRINITY, rule 3), never a silent endless one.
/// ⚠️ The caller watch MUST be armed before (`on_caller_end`): this is the first wait of a build.
pub(crate) fn hold_directory(target: &Path) -> Result<forge_os::Building, String> {
    if let Some(held) = forge_os::try_hold_building(target)? {
        return Ok(held);
    }
    say(&format!("waiting for {}: another build of this project, or an eviction, holds it", target.display()));
    let _declared = forge_os::admit::waiting("build directory");
    let limit_s = forge_os::wait_limit_s();
    let limit = Duration::from_millis(forge_os::until_limit_ms(limit_s, 0));
    forge_os::hold_building_within(target, limit)?.ok_or_else(|| format!("{}{limit_s} s of waiting for {} (wait-limit-s: never an endless wait)", forge_os::GAVE_UP, target.display()))
}
