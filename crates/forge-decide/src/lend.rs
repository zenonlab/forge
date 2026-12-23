//! Cores LENT to a build that runs: what the door gave it is guaranteed, what the machine leaves idle is lent on top.
//! Pure: the machine's cores, what the door's jobs hold and the build's memory are values.
//!
//! Why: the jobs of a build were fixed at its start. One started beside a VM kept 1 job after the VM ended, on a machine
//! with every core idle; one that gave way came back with 1 job and kept it.

use crate::Need;
use std::time::Duration;

/// How many cores this build may use NOW: `granted` (the door's, never less) plus its share of the idle ones.
/// `held` = the cores of every job of the door, this build's own included (a nested build's are its parent's: counted
/// there); `beside` = the other builds the idle ones are shared with.
/// 🛑 Memory first: never more jobs than `ceiling_mb`, the kernel's limit the door already gave it, holds at the MEASURED
/// need. Nothing more is asked of the door, so a loan can never take the room of another program. Unmeasured, or
/// `tight` (memory pressure, or this run already failed at its ceiling): nothing is lent.
pub fn jobs_with_loan(granted: u32, usable: u32, held: u32, beside: usize, need: Option<Need>, ceiling_mb: Option<u64>, tight: bool) -> u32 {
    let granted = granted.max(1);
    let (Some(need), Some(ceiling), false) = (need, ceiling_mb, tight) else { return granted };
    let share = usable.saturating_sub(held) / u32::try_from(beside).unwrap_or(u32::MAX).saturating_add(1);
    let most = granted.saturating_add(share).min(usable.max(granted));
    (granted..=most).rev().find(|&j| need.reserve(j) <= ceiling).unwrap_or(granted)
}

/// Is memory too short to lend cores? ANY of the three is enough: this run already failed at a ceiling (`failed_at`: MB, jobs),
/// this build just hit its own, or the machine is under pressure.
pub fn too_tight_to_lend(failed_at: Option<(u64, u32)>, hit_now: bool, pressed: bool) -> bool {
    [failed_at.is_some(), hit_now, pressed].contains(&true)
}

/// The same before the first look at the machine: the door has just let this build in, only an earlier failure counts.
pub fn too_tight_at_start(failed_at: Option<(u64, u32)>) -> bool {
    too_tight_to_lend(failed_at, false, false)
}

/// Woken by the door's ledger `since` the last full look: are the cores all there is to read again? Never when this
/// build is asked to give way, nor once a full look (floors, pressure, budget) is due: a ledger that moves without
/// end must not put that look off.
pub fn only_the_cores_moved(since: Duration, every: Duration, asked_by: Option<&str>) -> bool {
    asked_by.is_none() && since < every
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: Option<Need> = Some(Need { per_job_mb: 100, whole_mb: 1_200, inside_mb: 0 });

    #[test]
    fn idle_cores_are_lent_and_what_the_door_gave_is_never_taken_back() {
        // Twelve cores: a VM holds eleven, the build one; the VM ends.
        assert_eq!(jobs_with_loan(1, 12, 12, 0, SMALL, Some(2_400), false), 1);
        assert_eq!(jobs_with_loan(1, 12, 1, 0, SMALL, Some(2_400), false), 12);
        // Another job came for four of them.
        assert_eq!(jobs_with_loan(1, 12, 5, 0, SMALL, Some(2_400), false), 8);
        // More held than the machine has (less important jobs share): the grant stays.
        assert_eq!(jobs_with_loan(4, 12, 30, 0, SMALL, Some(2_400), false), 4);
        assert_eq!(jobs_with_loan(0, 12, 12, 0, SMALL, Some(2_400), false), 1);
        // Two builds share what is idle; a whole core or nothing.
        assert_eq!(jobs_with_loan(2, 12, 4, 1, SMALL, Some(2_400), false), 6);
        assert_eq!(jobs_with_loan(2, 12, 11, 1, SMALL, Some(2_400), false), 2);
        assert_eq!(jobs_with_loan(2, 12, 4, usize::MAX, SMALL, Some(2_400), false), 2);
    }

    #[test]
    fn a_loan_never_passes_the_memory_the_door_gave() {
        let big = Some(Need { per_job_mb: 700, whole_mb: 9_000, inside_mb: 0 });
        assert_eq!(jobs_with_loan(2, 12, 2, 0, big, Some(3_500), false), 5);
        assert_eq!(jobs_with_loan(2, 12, 2, 0, big, Some(3_499), false), 4);
        assert_eq!(jobs_with_loan(2, 12, 2, 0, big, Some(100), false), 2, "the grant is the door's own word");
        for (need, ceiling, tight) in [(None, Some(9_000), false), (big, None, false), (big, Some(9_000), true)] {
            assert_eq!(jobs_with_loan(2, 12, 2, 0, need, ceiling, tight), 2);
        }
    }

    #[test]
    fn a_ledger_that_moves_never_puts_off_the_full_look() {
        let (early, every) = (Duration::from_millis(999), Duration::from_secs(1));
        assert!(only_the_cores_moved(early, every, None));
        assert!(!only_the_cores_moved(every, every, None), "the full look is due");
        assert!(!only_the_cores_moved(early, every, Some("the VM")), "asked to give way");
        assert!(!only_the_cores_moved(every, every, Some("the VM")));
    }

    #[test]
    fn any_single_shortage_stops_the_loan() {
        assert!(!too_tight_to_lend(None, false, false));
        assert!(!too_tight_at_start(None) && too_tight_at_start(Some((900, 2))));
        for (failed, hit, pressed) in [(Some((900, 2)), false, false), (None, true, false), (None, false, true), (Some((900, 2)), true, true)] {
            assert!(too_tight_to_lend(failed, hit, pressed));
        }
    }
}
