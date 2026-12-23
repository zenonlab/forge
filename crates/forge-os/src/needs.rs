//! What a project's builds take on this machine, measured and kept: need, idle need, growth, last build.

use super::*;

/// Where a project's measured need lives: it must SURVIVE a reboot, or every project builds alone again on
/// 1 GB a job after each start (Arch mounts /tmp as a tmpfs: measured 06/12/2026, every need gone after the
/// bench VM restarted). Unix: /var/tmp, "preserved between system reboots" (FHS 3.0, 5.15), shared and sticky
/// like /tmp; Windows: the temp folder, already kept. ⚠️ NEVER /tmp for a need (place notes may: they are
/// believed only while their place is held).
pub fn need_file(project: &str) -> PathBuf {
    let f = shared_file(&format!("need-{project}"));
    if cfg!(unix) { Path::new("/var/tmp").join(f.file_name().expect("shared_file names a file")) } else { f }
}

/// The biggest growth of a project's RAM-disk target measured by a successful build (MB), kept beside its need.
/// 🛑 File `<project>.growth`: the growth of the target's OWN tree (`tree_mb`). The older `<project>.disk` held the
/// drive's free-space drop, which counted every other build writing to the same disk (2 332 MB kept for a 283 MB
/// target, 20/12/2026): never read again, removed at the first new measure.
pub fn read_disk_need(project: &str) -> Option<u64> {
    let f = need_file(&format!("{project}.growth"));
    std::fs::read_to_string(f).ok()?.trim().parse().ok()
}

/// Records what a successful build wrote to ITS target: the target's tree now minus `before_mb` (`tree_mb` read
/// before the build). 🛑 THE ONLY way a growth is written: it takes the target, never a number, so no shared
/// reading (drive free space, machine memory) can ever become one project's need again (class closed 20/12/2026).
pub fn record_own_growth(project: &str, target: &Path, before_mb: u64) {
    store_growth(project, forge_decide::own_growth_mb(before_mb, tree_mb(target)));
}

/// Writes it, never lower than what is known (a small build writes little; the next full one would not fit).
fn store_growth(project: &str, grown_mb: u64) {
    // ⚠️ 0 IS a measure (a runner writing elsewhere, e.g. the coquille in WSL): never left « unmeasured ».
    let keep = read_disk_need(project).unwrap_or(0).max(grown_mb);
    write_shared(&need_file(&format!("{project}.growth")), &format!("{keep}\n"));
    let _ = std::fs::remove_file(need_file(&format!("{project}.disk")));
}

/// What a build target holds, in MB: the files of ITS tree only, never the drive's free space (shared with every
/// other build writing to the same disk).
pub fn tree_mb(target: &Path) -> u64 {
    tree_bytes(target, &|_| false) / (1024 * 1024)
}

/// The last successful build of a project: its key (`forge_decide::build_key`) and the newest source time at its
/// start, kept beside its need (`<project>.last`, one line `<ms>\t<key>`): what the next build compares its rebuilt
/// units against.
pub fn read_last_build(project: &str) -> Option<(String, u128)> {
    let t = std::fs::read_to_string(need_file(&format!("{project}.last"))).ok()?;
    let (ms, key) = t.trim_end().split_once('\t')?;
    Some((key.to_string(), ms.parse().ok()?))
}

pub fn write_last_build(project: &str, key: &str, newest_ms: u128) {
    write_shared(&need_file(&format!("{project}.last")), &format!("{newest_ms}\t{key}\n"));
}

/// The newest source of a project at its last green build of EVERY release binary (`<project>.release`), what
/// `--install` may trust beside the file times (`forge_decide::stale_install`).
pub fn read_release_seen(project: &str) -> Option<u128> {
    std::fs::read_to_string(need_file(&format!("{project}.release"))).ok()?.trim_end().parse().ok()
}

pub fn write_release_seen(project: &str, newest_ms: u128) {
    write_shared(&need_file(&format!("{project}.release")), &format!("{newest_ms}\n"));
}

/// The MB of a project's directory lease (`forge_config::linux_lease`), trusted only while the door shows it alive.
pub fn read_leased(project: &str) -> Option<u64> {
    std::fs::read_to_string(need_file(&format!("{project}.leased"))).ok()?.trim().parse().ok()
}

pub fn write_leased(project: &str, mb: u64) {
    write_shared(&need_file(&format!("{project}.leased")), &format!("{mb}\n"));
}

/// The room a project's in-ceiling RAM disk had left after its last successful build (runner's
/// `ram-disk-free-mb`), kept beside its need. The LATEST value, never a maximum: it is a bound, not a need.
pub fn read_disk_free(project: &str) -> Option<u64> {
    std::fs::read_to_string(need_file(&format!("{project}.free"))).ok()?.trim().parse().ok()
}

pub fn write_disk_free(project: &str, free_mb: u64) {
    write_shared(&need_file(&format!("{project}.free")), &format!("{free_mb}\n"));
}

/// What the last successful build of a project wrote to its in-ceiling RAM disk (runner's `ram-disk-mb`): the LATEST value,
/// the size the next build most likely writes (`forge_decide::disk_ahead`). `None` = forgotten: a build was stopped at
/// its ceiling, the whole disk is counted again until one succeeds.
pub fn read_disk_wrote(project: &str) -> Option<u64> {
    std::fs::read_to_string(need_file(&format!("{project}.wrote"))).ok()?.trim().parse().ok()
}

pub fn write_disk_wrote(project: &str, wrote_mb: Option<u64>) {
    let f = need_file(&format!("{project}.wrote"));
    match wrote_mb {
        Some(mb) => write_shared(&f, &format!("{mb}\n")),
        None => drop(std::fs::remove_file(f)),
    }
}

/// What a build of `project` must read back before cargo starts (MB): the weight its last build started without the door
/// jobs it `needs` wrote, while one of them is gone; `None` = all held, or never seen (one turn then teaches it).
pub fn read_back_due(project: &str, needs: &[String]) -> Option<u64> {
    if crate::door_holds(needs) {
        return None;
    }
    std::fs::read_to_string(need_file(&format!("{project}.readback"))).ok()?.trim().parse().ok()
}

pub fn write_read_back(project: &str, mb: u64) {
    write_shared(&need_file(&format!("{project}.readback")), &format!("{mb}\n"));
}

/// The need a build of `project` asks the door NOW: none while it is provisional (measured crowded: alone, as
/// unmeasured), else the stored need, its RAM disk bounded by the room that disk has left (`forge_decide::admitted_need`). ⚠️ Every ADMISSION reads this; the stored need (read_need) is
/// only for measuring and growing it, never lowered by the bound.
pub fn need_now(project: &str) -> Option<forge_decide::Need> {
    forge_decide::admitted_need(read_need(project), need_is_provisional(project), forge_decide::disk_ahead(read_disk_free(project), read_disk_wrote(project)))
}

/// A project's need on THIS machine, as its last lone build left it: "<per job MB> <whole build MB> <in-ceiling RAM disk MB>".
pub fn read_need(project: &str) -> Option<forge_decide::Need> {
    let text = std::fs::read_to_string(need_file(project)).ok()?;
    let n: Vec<u64> = text.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    match n[..] {
        // Two numbers = written before the in-ceiling RAM disk was measured (none known).
        [per_job_mb, whole_mb] if per_job_mb > 0 && whole_mb > 0 => Some(forge_decide::Need { per_job_mb, whole_mb, inside_mb: 0 }),
        [per_job_mb, whole_mb, inside_mb] if per_job_mb > 0 && whole_mb > 0 => Some(forge_decide::Need { per_job_mb, whole_mb, inside_mb }),
        _ => None,
    }
}

pub fn write_need(project: &str, need: forge_decide::Need) {
    write_shared(&need_file(project), &format!("{} {} {}\n", need.per_job_mb, need.whole_mb, need.inside_mb));
}

/// The biggest job a successful lone build of `project` ever MEASURED (MB), beside its need: what a guess made at a
/// ceiling falls back to (`forge_decide::settled_need`). Never written from a guess.
pub fn read_measured_job(project: &str) -> Option<u64> {
    std::fs::read_to_string(need_file(&format!("{project}.job"))).ok()?.trim().parse().ok()
}

pub fn write_measured_job(project: &str, job_mb: u64) {
    write_shared(&need_file(&format!("{project}.job")), &format!("{job_mb}\n"));
}

/// The name a project's IDLE need is stored under: what a build with nothing to recompile takes
/// (`forge_decide::nothing_to_rebuild`), kept apart from the full need by the same functions, marker and growth included.
pub fn idle_name(project: &str) -> String {
    format!("{project}.idle")
}

/// Whether the stored need was measured CROWDED (`forge_decide::next_need`): a marker file beside the need.
pub fn need_is_provisional(project: &str) -> bool {
    need_file(&format!("{project}.crowded")).is_file()
}

pub fn set_need_provisional(project: &str, provisional: bool) {
    let f = need_file(&format!("{project}.crowded"));
    if provisional {
        write_shared(&f, "measured beside other builds: the next lone build replaces it\n");
    } else {
        let _ = std::fs::remove_file(f);
    }
}
