//! `forge [--conf <file>] <cargo arguments...>`: runs ONE cargo command for the project whose `forge.conf`
//! is found from the current folder upwards, under the machine-wide lock, with its build directory and
//! scratch files where the project declared them, watched against its floors and its budget.
//!   forge build --release -q -p x      any cargo command, arguments passed as they are
//!   forge --status                     the project's settings, what the machine has left, idle projects
//!   forge --print-target               the build directory alone (scripts run what they built from it)
//!   forge --hold-lock                  holds the machine lock until stdin closes (a build forge does not start)
//!   forge --install <binary> <folder>  copies the release binary in, the old one renamed aside, old copies removed
//! Exit codes: cargo's own; 4 refused; 5 over the size ceiling; 6 over budget; 7 cut under a floor.
//! This file only assembles: decisions in forge-decide, OS knowledge in forge-os, settings in forge-config.
#![forbid(unsafe_code)]

mod arbiter;
mod evict;
mod install;
mod lend;
mod project;

use arbiter::{Admitted, admission, door_wait, hold_directory, say_short_grant};
use evict::{evict_idle, evict_until_clear, floors, idle, lease_linux_dir, make_room, make_room_while};
use forge_config::Settings;
use forge_decide::{CUT, Floors, Idle, OVER_BUDGET, OVER_CEILING, REFUSED, STAMP, CACHE_MARK};
use install::{door_is_set, fill_machine_file, install, install_linux};
use project::{cache_fingerprint, hold_lock, journal, load, machine_file, newest_source, status};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Cut and give-back happen at most once a second (floors), the child's exit is noticed within 5 ms.
const WATCH_EVERY: Duration = Duration::from_secs(1);
/// Folders of the eviction root that are never a project's build directory.
const NEVER_EVICTED: &[&str] = &["tmp"];
/// The MB of the door lease of the idle build directories, next to them (`lease_build_dirs`).
const LEASE_FILE: &str = ".forge-lease";
/// The machine file's name beside the forge executable.
const MACHINE_FILE: &str = "forge-machine.conf";
/// Variable naming the lock forge holds for its child (`hand_down`): its value is the lock's name.
const LOCK_HELD: &str = "FORGE_LOCK_HELD";
/// First argument: this command is for the project's Linux build (`forge_config::linux_project`).
const LINUX_FLAG: &str = "--linux";
/// Journal size cap: past it, the older half is dropped.
const JOURNAL_MAX: u64 = 256 * 1024;

/// The build runs (set right after `forge_os::start`, cleared when it gives way): a caller that ends then lets it
/// finish (its incremental work is kept); a caller that ends while forge WAITS ends forge (`caller_ended`).
static BUILDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CALLER_GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// ⚠️ NEVER keep waiting for a caller that is gone: the place and the door claim would block every other build
/// for nothing (07/12/2026, twice). Code 7 (cut); the kernel releases the place, the door drops the claim.
fn caller_ended() {
    CALLER_GONE.store(true, std::sync::atomic::Ordering::SeqCst);
    if !BUILDING.load(std::sync::atomic::Ordering::SeqCst) {
        say("CUT: the caller ended while this build waited: nobody waits for it, place and memory claim released");
        std::process::exit(7);
    }
}

fn say(s: &str) {
    eprintln!("forge: {s}");
}

fn build(conf: &Path, s: &Settings, cargo_args: &[String]) -> i32 {
    let build_began = std::time::SystemTime::now();
    let base = conf.parent().unwrap_or(Path::new("."));
    let work = base.join(&s.workdir);
    let target = PathBuf::from(&s.target);
    let temp = PathBuf::from(&s.temp);
    // The newest source at the start: a later build that rebuilds with no newer source says why (operator 2026-12-20).
    let ms = |m: std::io::Result<std::fs::Metadata>| m.and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis());
    let mut newest_at_start: Option<(u128, String)> = None;
    newest_source(&work, &ms, &mut newest_at_start);
    let key = forge_decide::build_key(cargo_args);
    // A RAM disk not mounted (machine just started, or the OS took it away under memory exhaustion) is brought
    // back by the machine's own command (`bring-drive`), then checked again; never a build that would create
    // the folders elsewhere. WARNING: NEVER bring it back while memory is short: the OS removed it to give
    // that memory back (06/12/2026, Windows "virtual memory low"), and the build would take it again anyway.
    let missing = || target.ancestors().last().filter(|d| !d.as_os_str().is_empty() && !d.exists()).map(Path::to_path_buf);
    if let Some(drive) = missing() {
        let short = forge_decide::crossed(forge_os::reading(&work), forge_decide::Floors { disk_mb: 0, ..floors(s) });
        match (&s.bring_drive, short) {
            (Some(_), Some(c)) => {
                say(&format!("REFUSED: drive {} of {} does not exist, not brought back while memory is short ({c})", drive.display(), target.display()));
                return REFUSED;
            }
            (Some(cmd), None) => {
                let m = match forge_os::run(cmd, &work) {
                    Ok(c) => format!("bring-drive: {} => {c}", cmd.join(" ")),
                    Err(e) => format!("bring-drive: {} => {e}", cmd.join(" ")),
                };
                say(&m);
                if missing().is_some() {
                    say(&format!("REFUSED: drive {} of {} still does not exist after bring-drive", drive.display(), target.display()));
                    return REFUSED;
                }
                journal(s, &m);
            }
            (None, _) => {
                say(&format!("REFUSED: drive {} of {} does not exist", drive.display(), target.display()));
                return REFUSED;
            }
        }
    }
    if let Err(e) = std::fs::create_dir_all(&target) {
        say(&format!("REFUSED: cannot create {} ({e})", target.display()));
        return REFUSED;
    }
    // ⚠️ Held for the WHOLE build (dropped at the end of this function): no evictor deletes this directory meanwhile.
    forge_os::on_caller_end(caller_ended);
    let _building = match hold_directory(&target) {
        Ok(b) => b,
        Err(e) => {
            say(&e);
            return forge_decide::door_exit(&e, forge_os::GAVE_UP);
        }
    };
    // 🛑 spec/Building.tla, BuildingTempFirst.cfg: what the build needs inside its directory is created only once it
    // HOLDS it; created before, an evictor holding the marker meanwhile deletes it (the link then fails, 05/12).
    if let Err(e) = std::fs::create_dir_all(&temp) {
        say(&format!("REFUSED: cannot create {} ({e})", temp.display()));
        return REFUSED;
    }
    // ⚠️ « Empty » = no artifact: this build's own temp folder and lock marker are already in it (created just
    // above), so a plain « no entry » test was never true and nothing was ever restored (found 2026-12-20).
    let empty = forge_os::list_tree(&target, &|r| forge_decide::park_leaves_out(r)).is_empty();
    // PARK first: the whole build directory as it was evicted (only what changed was written there).
    let parked = s.park.as_deref().map(|p| Path::new(p).join(&s.name)).filter(|p| empty && p.join(forge_decide::PARK_MARK).is_file());
    // The need this build asks: its IDLE one when it has nothing to recompile as far as forge can tell, else the full one.
    let holds_artifacts = forge_decide::artifacts_present(s.runner.is_some(), forge_os::door_holds(&s.needs), empty, parked.is_some());
    let last = forge_os::read_last_build(&s.name);
    let idle_need = forge_os::idle_name(&s.name);
    let unchanged = forge_decide::nothing_to_rebuild(last.as_ref().map(|(k, t)| (k.as_str(), *t)), &key, newest_at_start.as_ref().map(|n| n.0), holds_artifacts);
    let mut need_of = if unchanged && forge_decide::idle_applies(forge_os::need_now(&idle_need), forge_os::need_now(&s.name)) { idle_need.clone() } else { s.name.clone() };
    if need_of == idle_need {
        say("nothing to recompile as far as the sources say: the door is asked what such a build takes, not a compilation's memory");
    }
    let mut adm = match admission(&s.lock, Some(&need_of), forge_os::ram_floor_mb(), &target, u32::MAX) {
        Ok(a) => a,
        Err(e) => {
            say(&e);
            return forge_decide::door_exit(&e, forge_os::GAVE_UP);
        }
    };
    let f = floors(s);
    let blind = forge_decide::blind(forge_os::reading(&target), f);
    if !blind.is_empty() {
        say(&format!("this OS cannot read {}: not watched on this machine", blind.join(", ")));
    }
    if forge_decide::crossed(forge_os::reading(&target), f).is_some() {
        for l in evict_until_clear(s, &target) {
            say(&l);
            journal(s, &l);
        }
        make_room(s, &work, &target);
        // 🛑 RAM still short is the memory door's to judge, never refused here: it waits (bounded) for what others
        // hold and refuses only what waiting cannot give. Two judges of one reserve disagreed (2026-12-23).
        if let Some(c) = forge_decide::crossed(forge_os::reading(&target), Floors { ram_mb: 0, ..f }) {
            say(&format!("REFUSED: {c}, nothing idle left to evict{}", if s.make_room.is_empty() { "" } else { " and make-room did not clear it" }));
            journal(s, &format!("refused: {c}"));
            return REFUSED;
        }
    }
    if let Some(from) = &parked {
        let t0 = Instant::now();
        match forge_os::copy_tree(from, &target, &|r| forge_decide::park_leaves_out(r)) {
            Ok(b) => say(&format!("parked build directory restored ({} MB, {} ms)", b / (1024 * 1024), t0.elapsed().as_millis())),
            Err(e) => say(&format!("parked build directory not restored (cargo rebuilds): {e}")),
        }
    }
    // Library cache: restored ONLY into an empty build directory.
    let fp = s.cache.as_ref().map(|_| cache_fingerprint(&work));
    if let (Some(cache), Some(fp)) = (s.cache.as_deref(), fp.as_deref()) {
        let cache = Path::new(cache);
        if empty && parked.is_none() && cache.join(CACHE_MARK).is_file() {
            let t0 = Instant::now();
            match forge_os::copy_tree(cache, &target, &|r| forge_decide::cache_leaves_out(r)) {
                Ok(b) => say(&format!("library cache restored ({} MB, {} ms){}", b / (1024 * 1024), t0.elapsed().as_millis(), if std::fs::read_to_string(cache.join(CACHE_MARK)).unwrap_or_default().trim() == fp { "" } else { ", made under other dependencies: cargo rebuilds what changed" })),
                Err(e) => say(&format!("library cache not restored: {e}")),
            }
        }
    }
    let tmp = temp.to_string_lossy().into_owned();
    let report = temp.join("forge-report");
    // A WSL runner's build lives in a scope the door reads (forge_decide::wsl_scope): counted once, never twice.
    let wsl = if cfg!(windows) { s.runner.as_deref().and_then(|r| forge_decide::wsl_scope(r, std::process::id())) } else { None };
    // The same runner holds the build's tokens itself: this system's mean nothing there.
    let (runner, tokens_at) = forge_decide::runner_and_tokens(s.runner.as_deref(), wsl.is_some());
    let (program, args): (&str, Vec<String>) = match &runner {
        Some(r) => (r[0].as_str(), r[1..].iter().chain(cargo_args).cloned().collect()),
        // 🛑 forge's temp handed to cargo ON ITS COMMAND LINE, never only by the environment: a user cargo config
        // `[env]` with force = true beat it in silence (17/12/2026, forge_decide::with_owned_env). A runner builds
        // elsewhere (WSL): its own system's temp, this Windows path means nothing there.
        None => (
            "cargo",
            forge_decide::with_owned_env(cargo_args, &tmp).unwrap_or_else(|| {
                say(&format!("temp {tmp} cannot be handed to cargo's command line (quote in the path): a cargo config [env] may override it"));
                cargo_args.to_vec()
            }),
        ),
    };
    let wsl_unit = wsl.as_ref().map(|(d, u)| format!("{d}/{u}.scope"));
    let budget = Duration::from_secs(s.budget_s);
    // The door of a cargo outside forge (forge_decide::cargo_door) is lifted for this build, and only that door: a
    // wrapper the caller or the config chose stays.
    let lift_door = std::env::var_os(forge_decide::WRAPPER_VAR).is_none() && door_is_set();
    let first = Instant::now();
    // Time spent waiting at the memory door: never the build's, taken off its budget (forge_decide::over_budget).
    let mut waited = Duration::ZERO;
    // One TURN per admission: a build that gives way under memory pressure starts again once admitted
    // (cargo keeps what it compiled: nothing is lost but the crates in flight).
    // Asked the arbiter again once make-room freed memory (see the door's refusal below): once per build.
    let mut readmitted = false;
    // The ceiling this run last failed AT: never asked again at or under it (forge_decide::above_hit).
    let mut last_hit: Option<(u64, u32)> = None;
    let code = loop {
        let mut env: Vec<(&str, String)> = forge_decide::OWNED_ENV.iter().map(|v| (*v, tmp.clone())).collect();
        env.push(("CARGO_TARGET_DIR", target.to_string_lossy().into_owned()));
        if lift_door {
            env.push((forge_decide::WRAPPER_VAR, String::new()));
        }
        // ⚠️ The jobs the ARBITER gave, handed down (WSLENV under Windows): never cargo's default of every core.
        // ⚠️ The place is HANDED DOWN: a child that would take a place (WSL's cargo wrapper runs forge
        // --hold-lock) MUST see that its parent holds one, or it waits for itself forever. The claim is true
        // exactly as long as this child lives (forge releases the place after it ends).
        // Both in ONE hand_down: WSLENV must name both (see hand_down).
        // The runner's report (forge_decide::Report) starts absent each turn: a stale one never measures.
        let _ = std::fs::remove_file(&report);
        let mut down = vec![
            ("CARGO_BUILD_JOBS", adm.jobs.to_string()),
            (LOCK_HELD, adm.place.name.clone()),
            (forge_os::REPORT_VAR, report.to_string_lossy().into_owned()),
        ];
        if let Some((_, unit)) = &wsl {
            down.push((forge_os::WSL_SCOPE_VAR, unit.clone()));
        }
        env.extend(forge_os::hand_down(&down));
        let mut lending = lend::Lending::new(&temp, tokens_at);
        env.extend(lending.env());
        if !adm.alone || adm.jobs < u32::try_from(forge_os::places()).unwrap_or(u32::MAX) {
            say(&format!("{} job(s), beside {} build(s)", adm.jobs, forge_os::building(forge_os::running(&s.lock, Some(adm.place.index))).len()));
        }
        // ⚠️ The build's tree dies with forge, however forge dies (forge_os::TreeGuard): `guard` is released on
        // every path where forge itself ends the build, NEVER dropped silently.
        // What the build will write to a RAM-disk target is memory too (the disk driver's): held beside.
        // A runner that reported its own RAM disk builds THERE: no phantom floor beside it (forge_decide::beside_mb).
        let in_ceiling_disk = forge_os::read_need(&s.name).is_some_and(|n| n.inside_mb > 0) || forge_os::read_disk_free(&s.name).is_some();
        // What the target already holds is already taken from the machine: reserved once, never twice.
        // 🛑 ONE reading of what this target holds, read again after the build: its growth is THIS build's (see below).
        let own_before_mb = if s.ram_target { forge_os::tree_mb(&target) } else { 0 };
        let already_mb = if in_ceiling_disk { 0 } else { own_before_mb };
        let beside = forge_decide::beside_mb(s.ram_target, forge_os::read_disk_need(&need_of), in_ceiling_disk, already_mb);
        let job = format!("{}{}", forge_os::BUILD_JOB, s.name);
        // The door jobs this build needs (forge.conf `needs`): never asked to stop for it, even while it waits.
        let needs: Vec<&str> = s.needs.iter().map(String::as_str).collect();
        // ⚠️ The door is asked WITHOUT waiting first: forge's arithmetic and the door's may disagree (the door
        // also counts a WSL VM inside vmmemWSL), and a silent wait there held the place for 18 min behind an
        // idle bench VM (2026-12-07). Refused ⇒ SAID, make-room run while the door still refuses, then wait.
        // A door job it needs is gone: what that job held is read back first, and weighs in the floor.
        let zone_gone = !forge_os::door_holds(&s.needs);
        let back = forge_os::read_back_due(&s.name, &s.needs);
        adm.ceiling = forge_decide::above_hit(forge_decide::with_read_back(adm.ceiling, back), last_hit, adm.jobs);
        let asked = forge_os::start(&job, adm.ceiling, beside, s.priority, false, adm.jobs, &needs, program, &args, &work, &env, wsl_unit.as_deref());
        let started = match asked {
            // ⚠️ Cores held by builds or work at least as important: WAIT for them (the kernel wakes the door at their
            // end), never a failure and never make-room (cores are not memory: nothing to free).
            Err(e) if e.starts_with(forge_os::DOOR_CORES_BUSY) => {
                let l = format!("waiting for cores ({e})");
                say(&l);
                journal(s, &l);
                door_wait(s, &mut adm, &job, beside, &needs, program, &args, &work, &env, wsl_unit.as_deref(), &mut waited)
            }
            Err(e) if e.starts_with(forge_os::DOOR_REFUSED) => {
                let l = forge_decide::door_refused(&e, !s.make_room.is_empty());
                say(&l);
                journal(s, &l);
                // The door grants anything between min and max: MIN is what must fit.
                let fits = |a: &Admitted| forge_os::door_fits(a.ceiling.0.saturating_add(beside));
                make_room_while(s, &work, &|| !fits(&adm));
                // ⚠️ make-room may have freed far more than the refused part (a stopped VM gives its whole memory):
                // the jobs were counted BEFORE it, so the arbiter is asked again, ONCE (never a loop with the halving
                // below). 08/12/2026: 4 jobs counted beside a running VM, VM stopped, 4 kept: 55.0 s.
                if forge_decide::readmit_after_room(readmitted, !s.make_room.is_empty()) {
                    readmitted = true;
                    drop(adm);
                    adm = match admission(&s.lock, Some(&need_of), forge_os::ram_floor_mb(), &target, u32::MAX) {
                        Ok(a) => a,
                        Err(e) => {
                            say(&e);
                            return forge_decide::door_exit(&e, forge_os::GAVE_UP);
                        }
                    };
                    continue;
                }
                // ⚠️ Still refused with nothing to wait for: fewer jobs, a smaller reservation, NEVER an endless wait
                // (07/12/2026: 12 jobs, 6956 MB, the door could grant 6906; the test run waited until the bench cut it).
                if !fits(&adm) {
                    // The door is asked for each smaller count, its least ceiling as `admission` would compute it.
                    // Unmeasured: the ceiling does not shrink with the jobs, so it halves as before.
                    let (need, half) = (forge_os::need_now(&need_of), adm.jobs / 2);
                    let door = |j: u32| match need {
                        Some(n) => forge_os::door_fits(forge_decide::with_read_back(forge_decide::ceiling(Some(n), n.reserve(j), 0), back).0.saturating_add(beside)),
                        None => j <= half,
                    };
                    if let Some(fewer) = forge_decide::fewer_jobs(adm.jobs, door) {
                        let l = format!("still refused by the door: {fewer} job(s) instead of {}", adm.jobs);
                        say(&l);
                        journal(s, &l);
                        drop(adm);
                        adm = match admission(&s.lock, Some(&need_of), forge_os::ram_floor_mb(), &target, fewer) {
                            Ok(a) => a,
                            Err(e) => {
                                say(&e);
                                return forge_decide::door_exit(&e, forge_os::GAVE_UP);
                            }
                        };
                        continue;
                    }
                }
                door_wait(s, &mut adm, &job, beside, &needs, program, &args, &work, &env, wsl_unit.as_deref(), &mut waited)
            }
            r => r,
        };
        let (mut child, mut guard) = match started {
            Ok(c) => {
                BUILDING.store(true, std::sync::atomic::Ordering::SeqCst);
                c
            }
            Err(e) => {
                say(&e);
                return forge_decide::door_exit(&e, forge_os::GAVE_UP);
            }
        };
        // ⚠️ Once STARTED, never before: the door may make this build wait, then give it more or fewer jobs.
        let granted = guard.cores().unwrap_or(adm.jobs);
        say_short_grant(granted, &need_of);
        lending.started(granted, child.stdin.take());
        // The KERNEL says when cargo ends (a waiting thread), never a polling loop: the main thread only wakes
        // once a second to judge the floors, the pressure and the budget (the only legitimate timer: running
        // vs stuck cannot be decided).
        let (tx, rx) = std::sync::mpsc::channel();
        // 🛑 An ask to give way is a ledger write: the kernel wakes this loop at once (`None`), never the
        // once-a-second turn (2026-12-20: a bench copy of rank 2 waited 568 ms behind such a look).
        let wake = tx.clone();
        std::thread::spawn(move || loop {
            forge_os::TreeGuard::wait_ledger_change(WATCH_EVERY);
            if wake.send(None).is_err() {
                break;
            }
        });
        std::thread::spawn(move || {
            let _ = tx.send(Some(forge_os::ended("cargo", child.wait())));
        });
        let mut last_turn = Instant::now();
        let mut grace_used = false;
        let mut lowest = adm.start_ram;
        let mut crowded = !adm.alone;
        let mut high_since: Option<Instant> = None;
        let mut kernel_told = false;
        let mut hit = false;
        // What the last watch turn saw: the builds beside this one, and memory too short to lend cores.
        let (mut beside, mut tight) = (usize::from(crowded), forge_decide::too_tight_at_start(last_hit));
        let end = |guard: &mut forge_os::TreeGuard, m: &str| {
            guard.stop();
            let until = Instant::now() + Duration::from_secs(5);
            while let Ok(None) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {}
            guard.release();
            say(m);
            journal(s, m);
        };
        let turn = loop {
            let left = budget.saturating_sub(first.elapsed().saturating_sub(waited));
            match rx.recv_timeout(left.min(WATCH_EVERY)) {
                Ok(Some(c)) => break Ok(c),
                // Woken by the ledger: only an ask to give way is judged before the turn is due (the floors stay
                // judged once a second, whatever the ledger does).
                Ok(None) if forge_decide::only_the_cores_moved(last_turn.elapsed(), WATCH_EVERY, guard.asked_to_yield().as_deref()) => {
                    // A job came or left: the cores it takes or leaves are read at once.
                    lending.judge(beside, &need_of, guard.ceiling_mb(), tight);
                    continue;
                }
                Ok(None) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break Ok(1),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            last_turn = Instant::now();
            // Linux reads the hit only while the scope lives: asked every watch turn (Windows keeps it).
            hit |= guard.hit_ceiling();
            if let Some(mb) = guard.grow() {
                eprintln!("forge: memory ceiling raised to {mb} MB while it compiles (nobody held that room)");
            }
            if forge_decide::over_budget(first.elapsed(), waited, budget) {
                end(&mut guard, &format!("OVER BUDGET: cargo {} ran past {} s; its own process tree was stopped", cargo_args.join(" "), s.budget_s));
                return OVER_BUDGET;
            }
            let r = forge_os::reading(&target);
            lowest = match (lowest, forge_os::memory_left(r)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let others = forge_os::building(forge_os::running(&s.lock, Some(adm.place.index)));
            crowded |= !others.is_empty();
            let youngest = others.iter().all(|o| o.started <= adm.place.started);
            let give_way = forge_decide::on_pressure(youngest, others.is_empty(), adm.jobs);
            let yield_now = |why: String| match give_way {
                forge_decide::Yield::Retry { jobs } => Some((why, jobs)),
                forge_decide::Yield::Keep => None,
            };
            let psi = forge_os::memory_pressure();
            beside = others.len();
            tight = forge_decide::too_tight_to_lend(last_hit, hit, forge_decide::pressure(forge_os::memory_left(r), forge_os::ram_floor_mb(), psi));
            lending.judge(beside, &need_of, guard.ceiling_mb(), tight);
            // Since when the kernel's stall has stayed at the OS killer's level (forge_decide::CUT_FULL_PCT).
            high_since = if psi.is_some_and(|p| p >= forge_decide::CUT_FULL_PCT) { high_since.or(Some(Instant::now())) } else { None };
            let mut gave_way = None;
            if forge_decide::crossed(r, f).is_some() {
                // Give back first: a turn that evicted something NEVER cuts; cut only when nothing is left to give.
                let given = evict_until_clear(s, &target);
                for l in &given {
                    say(l);
                    journal(s, l);
                }
                if given.is_empty() && let Some(c) = forge_decide::crossed(forge_os::reading(&target), f) {
                    let now = forge_os::reading(&target);
                    let ram_low = forge_decide::pressure(forge_os::memory_left(now), forge_os::ram_floor_mb(), None);
                    // Only the RAM reserve crossed, alone, where the kernel reports stalls (Linux): the kernel
                    // decides, never this floor alone (forge_decide::cut_alone; measured on the 2 GB VM).
                    let kernel_decides = ram_low && others.is_empty() && psi.is_some() && forge_decide::crossed(now, forge_decide::Floors { ram_mb: 0, ..f }).is_none();
                    let held_s = high_since.map(|t| t.elapsed().as_secs());
                    if ram_low && !others.is_empty() {
                        // Several builds: the youngest gives way, the older ones keep their work (no cut).
                        gave_way = yield_now(c);
                    } else if kernel_decides && grace_used {
                        // make-room already ran once in this run: never again each second while the kernel decides.
                        gave_way = yield_now(c.clone());
                        if gave_way.is_none() && forge_decide::cut_alone(true, true, held_s) {
                            end(&mut guard, &format!("CUT: {c}, and the kernel stalled every task {} % of the time for {} s: this machine cannot hold this build", forge_decide::CUT_FULL_PCT, forge_decide::CUT_FULL_FOR_S));
                            return CUT;
                        }
                        if gave_way.is_none() && !kernel_told {
                            say(&format!("{c} with a single job: the kernel decides (cut at a stall of {} % held {} s; on true exhaustion it kills this build first)", forge_decide::CUT_FULL_PCT, forge_decide::CUT_FULL_FOR_S));
                            kernel_told = true;
                        }
                    } else {
                        let (ran, cleared) = make_room(s, &work, &target);
                        let (cut, g) = forge_decide::cut_after_room(ran, cleared, grace_used);
                        grace_used = g;
                        if cut {
                            let c = forge_decide::crossed(forge_os::reading(&target), f).unwrap_or_else(|| "a floor".into());
                            gave_way = if ram_low { yield_now(c.clone()) } else { None };
                            if gave_way.is_none() && !(kernel_decides && !forge_decide::cut_alone(true, true, held_s)) {
                                end(&mut guard, &format!("CUT: {c}; cargo's own process tree was stopped"));
                                return CUT;
                            }
                        }
                    }
                }
            } else if forge_decide::pressure(forge_os::memory_left(r), forge_os::ram_floor_mb(), psi) {
                let left = forge_os::memory_left(r).map_or("unknown".into(), |m| format!("{m} MB"));
                let why = format!("memory pressure (memory left {left}, reserve {} MB{})", forge_os::ram_floor_mb(), psi.map_or(String::new(), |p| format!(", PSI full avg10 {p:.1} %")));
                gave_way = yield_now(why.clone());
                // ⚠️ Alone with ONE job and the machine really failing (its reserve eaten, or the OS killer's own
                // stall held, forge_decide::cut_alone): this machine cannot hold this build. Cut it rather than
                // let the whole machine thrash. A milder stall keeps going: a cut throws the build away.
                let reserve_eaten = forge_decide::pressure(forge_os::memory_left(r), forge_os::ram_floor_mb(), None);
                if gave_way.is_none() && others.is_empty() && forge_decide::cut_alone(reserve_eaten, psi.is_some(), high_since.map(|t| t.elapsed().as_secs())) {
                    end(&mut guard, &format!("CUT: {why} with a single job and nothing else building: this machine cannot hold this build"));
                    return CUT;
                }
            }
            // A more important job waits at the memory door for the room this build holds: it gives way
            // with the same jobs, and the door lets it back once that job is done (admit's claim).
            if gave_way.is_none() && let Some(who) = guard.asked_to_yield() {
                gave_way = Some((format!("{who} matters more and waits for the memory this build holds"), adm.jobs));
            }
            if let Some((why, jobs)) = gave_way {
                end(&mut guard, &format!("GAVE WAY: {why}; its tree was stopped, it starts again with {jobs} job(s) once there is room"));
                break Err(jobs);
            }
        };
        // A build that failed AT its memory ceiling failed for want of memory, not for its code: its need grows
        // and it starts again (the door decides whether the machine holds the bigger ceiling, else REFUSED).
        hit |= guard.hit_ceiling();
        let turn = match turn {
            // The runner's own word counts too (`ceiling-exit`): a WSL build is killed in its scope, out of sight.
            Ok(code) if code != 0 && (hit || s.ceiling_exit == Some(code)) => {
                let at = guard.ceiling_mb().unwrap_or(adm.ceiling.1);
                let jobs = lending.most();
                last_hit = Some((at, jobs));
                // What its RAM disk took when it was stopped (the runner reports it on its ceiling-exit too): that
                // part grows the disk, never the jobs (forge_decide::grown_need).
                let disk_at_hit = std::fs::read_to_string(&report).ok().and_then(|t| forge_decide::parse_report(&t).ok()).and_then(|r| r.ram_disk_mb);
                if zone_gone && let Some(mb) = disk_at_hit {
                    forge_os::write_read_back(&s.name, mb);
                }
                if need_of == idle_need {
                    // It had something to do after all (or its tests took more): the full need, all its jobs. That
                    // need itself did not fail: never grown here.
                    if let Some(n) = forge_decide::idle_after_hit(forge_os::read_need(&idle_need), at, jobs, disk_at_hit) {
                        forge_os::write_need(&idle_need, n);
                    }
                    need_of = s.name.clone();
                    let m = format!("OVER ITS IDLE CEILING: more to do than the sources said ({at} MB given); it starts again with a compilation's memory");
                    say(&m);
                    journal(s, &m);
                    Err(u32::MAX)
                } else {
                    let grown = forge_decide::grown_need(forge_os::read_need(&s.name), at, jobs, disk_at_hit);
                    forge_os::write_need(&s.name, grown);
                    forge_os::write_disk_wrote(&s.name, None);
                    let m = format!("OVER ITS MEMORY CEILING: cargo failed at the {at} MB the door gave it; its need is now {} MB, it starts again", grown.whole_mb);
                    say(&m);
                    journal(s, &m);
                    Err(adm.jobs)
                }
            }
            t => t,
        };
        match turn {
            Ok(code) => {
                // The need on THIS machine: what the runner reported (its biggest process, its in-ceiling RAM
                // disk), else the biggest single process (native builds) or the RAM it took over its jobs.
                let took = match (adm.start_ram, lowest) {
                    (Some(a), Some(l)) => a.saturating_sub(l),
                    _ => 0,
                };
                let whole = took.max(forge_os::peak_build_mb().unwrap_or(0));
                let reported = match std::fs::read_to_string(&report) {
                    Ok(t) => forge_decide::parse_report(&t).unwrap_or_else(|e| {
                        say(&format!("runner report refused, measured without it: {e}"));
                        forge_decide::Report::default()
                    }),
                    Err(_) => forge_decide::Report::default(),
                };
                let measured = forge_decide::measured_from(took, lending.most(), forge_os::peak_process_mb(), whole, reported);
                // What it recompiled decides WHICH need it measured: nothing ⇒ the idle one (forge_decide::nothing_to_rebuild),
                // never the full one; unknown (a runner that does not say) ⇒ the full one, as before.
                let units = forge_os::rebuilt_units(&target, build_began);
                let rebuilt = forge_decide::rebuilt_count(&units, reported.rebuilt_units, s.runner.is_some());
                let measures = if rebuilt == Some(0) { &idle_need } else { &s.name };
                let known = forge_os::read_need(measures);
                // A guess made at a ceiling ends here (settled_need); a runner that does not say what it rebuilt proves nothing.
                let says = rebuilt.is_some();
                let floor = if says { forge_decide::settled_need(known, forge_os::read_measured_job(measures)) } else { known };
                // A crowded build counts the others' memory as its own: kept only when nothing is known, PROVISIONAL (next_need).
                // ⚠️ Only a build that SUCCEEDED measures: a refused or failed one ran a fraction of the work
                // (measured 06/12/2026: a runner refused at once wrote "4 MB", every core would then be given).
                // The RAM-disk growth = what THIS target grew by (never lowered: forge_os::record_own_growth, its only door).
                // ⚠️ NEVER the drive's free space again: it counted every other build writing to the same RAM disk
                // at the same time, kept as a maximum forever. Paid on 2026-12-20: forge's need read 2 332 MB for a
                // 283 MB target, `forge test` of binaries already built asked 5 125 MB and waited 600 s, given up.
                if code == 0 && s.ram_target {
                    forge_os::record_own_growth(measures, &target, own_before_mb);
                }
                if let Some(mb) = forge_decide::disk_written(code, reported) {
                    forge_os::write_disk_wrote(measures, Some(mb));
                    if zone_gone {
                        forge_os::write_read_back(&s.name, mb);
                    }
                }
                // The room its RAM disk has left: the bound of the next build's disk (always the latest, never a maximum).
                if code == 0
                    && let Some(free) = reported.ram_disk_free_mb
                {
                    forge_os::write_disk_free(&s.name, free);
                }
                if code == 0
                    && let Some(m) = measured
                    && let Some((need, provisional)) = forge_decide::next_need(floor, forge_os::need_is_provisional(measures), m, crowded)
                {
                    if Some(need) != known {
                        forge_os::write_need(measures, need);
                    }
                    forge_os::set_need_provisional(measures, provisional);
                    if let Some(mb) = forge_decide::job_measured(says, provisional, need) {
                        forge_os::write_measured_job(measures, mb);
                    }
                }
                say(&forge_decide::rebuilt_line(&units, rebuilt, reported.rebuilt_units.is_some()));
                if code == 0
                    && let Some((newest, _)) = &newest_at_start
                {
                    if let Some(l) = forge_decide::rebuild_without_change(last.as_ref().map(|(k, t)| (k.as_str(), *t)), &key, *newest, rebuilt.unwrap_or(0)) {
                        say(&l);
                        journal(s, &l);
                    }
                    if forge_decide::speaks_for_its_key(cargo_args) {
                        forge_os::write_last_build(&s.name, &key, *newest);
                    }
                    if forge_decide::builds_every_release_binary(cargo_args, &std::fs::read_to_string(work.join("Cargo.toml")).unwrap_or_default()) {
                        forge_os::write_release_seen(&s.name, *newest);
                    }
                }
                break code;
            }
            Err(jobs) => {
                let lock = s.lock.clone();
                drop(adm);
                // It gave way and waits again: a caller already gone ends it now (never a wait for nobody).
                BUILDING.store(false, std::sync::atomic::Ordering::SeqCst);
                if CALLER_GONE.load(std::sync::atomic::Ordering::SeqCst) {
                    caller_ended();
                }
                adm = match admission(&lock, Some(&need_of), forge_os::ram_floor_mb(), &target, jobs) {
                    Ok(a) => a,
                    Err(e) => {
                        say(&e);
                        return forge_decide::door_exit(&e, forge_os::GAVE_UP);
                    }
                };
            }
        }
    };
    drop(adm);
    let _ = std::fs::write(target.join(STAMP), forge_os::now().to_string());
    let secs = first.elapsed().as_secs_f32();
    if code == 0 {
        if let Some(ceiling) = s.ceiling_mb {
            let mb = forge_os::tree_bytes(&target, &|r| r.split(['/', '\\']).any(|c| c == "incremental")) / (1024 * 1024);
            if mb > ceiling {
                let m = format!("OVER CEILING: {} is {mb} MB without incremental (ceiling {ceiling}): split the crate or drop a library, never raise the ceiling", target.display());
                say(&m);
                journal(s, &m);
                return OVER_CEILING;
            }
        }
        // Library cache rewritten ONLY when its fingerprint changed: the SSD sees a write only then.
        if let (Some(cache), Some(fp)) = (s.cache.as_deref(), fp.as_deref()) {
            let cache = Path::new(cache);
            if std::fs::read_to_string(cache.join(CACHE_MARK)).unwrap_or_default().trim() != fp {
                let fresh = cache.with_extension("forge-new");
                let _ = std::fs::remove_dir_all(&fresh);
                match forge_os::copy_tree(&target, &fresh, &|r| forge_decide::cache_leaves_out(r)).and_then(|b| {
                    std::fs::write(fresh.join(CACHE_MARK), fp).map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_dir_all(cache);
                    std::fs::rename(&fresh, cache).map_err(|e| e.to_string())?;
                    Ok(b)
                }) {
                    Ok(b) => say(&format!("library cache rewritten ({} MB): dependencies changed", b / (1024 * 1024))),
                    Err(e) => say(&format!("library cache not rewritten: {e}")),
                }
            }
        }
    }
    journal(s, &format!("cargo {} => {code} in {secs:.1} s", cargo_args.join(" ")));
    code
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == "--hold-lock" {
        std::process::exit(hold_lock());
    }
    // Started by forge itself next to each build on Unix (forge_os::start), never by hand.
    if args.len() == 1 && args[0] == "--guard" {
        std::process::exit(forge_os::guard_main());
    }
    // Machine-wide, outside any project: never reads a forge.conf.
    if args.len() == 1 && args[0] == "--evict-idle" {
        std::process::exit(evict_idle(false));
    }
    if args.len() == 2 && args[0] == "--evict-idle" && args[1] == "all" {
        std::process::exit(evict_idle(true));
    }
    // Before any settings are read: the file it completes may lack a key this forge requires.
    if args.len() == 2 && args[0] == "--fill-machine" {
        std::process::exit(fill_machine_file(Path::new(&args[1])));
    }
    let linux = args.first().is_some_and(|a| a == LINUX_FLAG);
    let code = match load(&mut args) {
        Err(e) => {
            say(&e);
            REFUSED
        }
        Ok((conf, s)) => match args.first().map(String::as_str) {
            Some("--status") => status(&conf, &s),
            // For scripts that run what was built (`$(forge --print-target)/debug/x`): nothing else printed.
            Some("--print-target") => {
                println!("{}", s.target);
                0
            }
            Some("--install") if args.len() == 3 && linux => install_linux(&s, &args[1], &args[2]),
            Some("--install") if args.len() == 3 => install(&s, &args[1], &forge_os::native_folder(&args[2])),
            Some("--check") => {
                println!("forge.conf read whole: OK ({})", conf.display());
                0
            }
            None => {
                say("usage: forge [--linux] [--conf <file>] <cargo arguments> | --status | --check");
                REFUSED
            }
            Some(_) if linux => {
                let code = build(&conf, &s, &args);
                lease_linux_dir(&s);
                code
            }
            Some(_) => build(&conf, &s, &args),
        },
    };
    std::process::exit(code);
}

#[cfg(test)]
mod caller_guard {
    /// The caller watch is armed BEFORE the first wait (place or door): a caller killed while forge waits ends
    /// forge (07/12/2026: two orphans held the machine's builds). Red on a sabotage: the watch removed.
    #[test]
    fn the_caller_watch_is_armed_before_the_first_wait() {
        assert_eq!(armed_first(include_str!("main.rs")), Ok(()));
        let sab = include_str!("main.rs").replace("\r\n", "\n").replacen("    forge_os::on_caller_end(caller_ended);\n", "", 1);
        assert!(armed_first(&sab).is_err(), "guard blind to the watch removed");
    }

    fn armed_first(src: &str) -> Result<(), String> {
        let src = src.replace("\r\n", "\n");
        let w = src.find("    forge_os::on_caller_end(caller_ended);\n").ok_or("caller watch never armed")?;
        let a = src.find("hold_directory(&target)").ok_or("no hold of the build directory")?;
        if w < a && src.find("let mut adm = match admission(").is_some_and(|x| a < x) { Ok(()) } else { Err("caller watch armed after the first wait".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::BUILDING;

    /// Every source of this binary: a guard that reads one file is blind to what moves to another.
    const SOURCES: [(&str, &str); 6] = [("lend.rs", include_str!("lend.rs")), ("main.rs", include_str!("main.rs")), ("arbiter.rs", include_str!("arbiter.rs")), ("evict.rs", include_str!("evict.rs")), ("install.rs", include_str!("install.rs")), ("project.rs", include_str!("project.rs"))];

    /// A caller that ends while forge waits for its place ends forge (`caller_ended`): that holds only if
    /// nothing counts as building before `forge_os::start`. Sabotage (seen blind by assay, 2026-12-11): `true`.
    #[test]
    fn nothing_builds_before_the_build_starts() {
        assert!(!BUILDING.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// The `forge_os::start` calls that WAIT (`s.priority, true,`) outside `door_wait`: each one would hold its
    /// place's whole reservation while it waits (the Trinity's rule 3).
    fn waits_outside_door_wait(src: &str) -> Vec<String> {
        let src = src.replace("\r\n", "\n");
        let body = src.split("\nmod tests {").next().unwrap_or(&src);
        let mut out = Vec::new();
        let mut inside = false;
        for l in body.lines() {
            if l.starts_with("pub(crate) fn door_wait(") {
                inside = true;
            } else if inside && l.starts_with('}') {
                inside = false;
            } else if !inside && l.contains("forge_os::start(") && l.contains("s.priority, true,") {
                out.push(l.trim().to_string());
            }
        }
        out
    }

    /// THE TRINITY, rule 3: a build waits at the memory door ONLY through `door_wait`, which reserves nothing while
    /// it waits. Sabotage seen red: a waiting `forge_os::start` written back in `run` (as it was until 2026-12-20).
    #[test]
    fn a_build_waits_at_the_door_only_through_door_wait() {
        for (file, src) in SOURCES {
            assert_eq!(waits_outside_door_wait(src), Vec::<String>::new(), "{file}");
        }
        let src = include_str!("main.rs");
        let body = src.split("\nmod tests {").next().unwrap_or(src);
        assert_eq!(body.matches("door_wait(s, &mut adm,").count(), 2, "both door waits (cores, memory) go through door_wait");
        let sabotaged = "fn run() {\n    let r = forge_os::start(&job, adm.ceiling, beside, s.priority, true, adm.jobs);\n}\n";
        assert_eq!(waits_outside_door_wait(sabotaged).len(), 1, "a waiting start outside door_wait is seen");
    }

    /// Body of `fn <name>(` up to its closing brace at the start of a line.
    fn body_of<'a>(src: &'a str, name: &str) -> &'a str {
        let from = src.find(&format!("\npub(crate) fn {name}(")).map_or("", |i| &src[i..]);
        from.find("\n}\n").map_or(from, |e| &from[..e])
    }

    /// Every wait for room forge does ON ITS OWN is declared in the caller's wait report (`admit::waiting`), so a bench
    /// takes it off its limit (2026-12-20: a bench step cut at 60 s while its build was green). Sabotage: the
    /// declaration removed from one of them is seen.
    #[test]
    fn every_wait_of_forges_own_is_declared_in_the_wait_report() {
        let src = include_str!("arbiter.rs");
        for (src, f) in [(src, "admission"), (src, "hold_directory"), (include_str!("evict.rs"), "make_room_while")] {
            assert!(body_of(src, f).contains("admit::waiting("), "{f} waits for room without declaring it");
        }
        let sabotaged = src.replacen("admit::waiting(\"arbiter\")", "None.unwrap()", 1);
        assert!(!body_of(&sabotaged, "admission").contains("admit::waiting("), "the guard sees a wait left undeclared");
    }
}
