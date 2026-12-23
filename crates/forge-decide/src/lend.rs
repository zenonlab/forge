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

/// The words a runner on another system starts its build through, so that it can hold the build's tokens there: a shell
/// that reads what to do on its standard input. 🛑 Nothing to quote here: `wsl -- <words>` hands them to one more shell,
/// which would expand every `$`.
pub const FAR_RUNNER: [&str; 3] = ["bash", "-s", "--"];

/// `runner` with its command started through `FAR_RUNNER`, or `None`: where its command begins is not said (no `--`,
/// `-e` nor `--exec`), and the build keeps cargo's fixed jobs.
pub fn far_runner(runner: &[String]) -> Option<Vec<String>> {
    let at = 1 + runner.iter().position(|w| ["--", "-e", "--exec"].contains(&w.as_str()))?;
    let command = runner.get(at..).filter(|c| !c.is_empty())?;
    Some(runner[..at].iter().cloned().chain(FAR_RUNNER.map(String::from)).chain(command.iter().cloned()).collect())
}

/// Who holds a build's tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokensAt {
    /// This system.
    Here,
    /// The runner, on the other system it starts the build on.
    Runner,
    /// Nobody: cargo keeps its fixed jobs.
    Nobody,
}

/// The runner a build really starts, and who holds its tokens. `far`: the runner starts the build on another system,
/// where this one's tokens mean nothing.
pub fn runner_and_tokens(runner: Option<&[String]>, far: bool) -> (Option<Vec<String>>, TokensAt) {
    let own = runner.map(<[String]>::to_vec);
    if !far {
        return (own, TokensAt::Here);
    }
    match runner.and_then(far_runner) {
        Some(through) => (Some(through), TokensAt::Runner),
        None => (own, TokensAt::Nobody),
    }
}

/// Does this command start through `FAR_RUNNER`? Its standard input is then the way to its tokens.
pub fn holds_its_tokens(args: &[String]) -> bool {
    args.windows(FAR_RUNNER.len()).any(|w| w == FAR_RUNNER)
}

/// Is this loan worth saying? Only one that was really `handed` to the build and passes the most it ever had: a loan
/// nobody holds would be said, then counted in the measures, without having existed.
pub fn new_loan(handed: bool, jobs: u32, most: u32) -> bool {
    handed && jobs > most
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

    #[test]
    fn a_far_build_starts_through_the_shell_that_holds_its_tokens() {
        let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let of = |s: &str| far_runner(&words(s)).map(|w| w.join(" "));
        assert_eq!(of("wsl -d arch -u root -- sh build.sh -- x").as_deref(), Some("wsl -d arch -u root -- bash -s -- sh build.sh -- x"));
        assert_eq!(of("wsl -d arch -e cargo").as_deref(), Some("wsl -d arch -e bash -s -- cargo"));
        assert_eq!(of("wsl --exec cargo").as_deref(), Some("wsl --exec bash -s -- cargo"));
        for unsaid in ["wsl -d arch cargo", "wsl -d arch --", ""] {
            assert_eq!(of(unsaid), None, "{unsaid}");
        }
        let (wsl, plain) = (words("wsl -d arch -- cargo"), words("wsl -d arch cargo"));
        let through = words("wsl -d arch -- bash -s -- cargo");
        assert_eq!(runner_and_tokens(Some(&wsl), true), (Some(through.clone()), TokensAt::Runner));
        assert_eq!(runner_and_tokens(Some(&plain), true), (Some(plain.clone()), TokensAt::Nobody), "nobody holds them: fixed jobs");
        assert_eq!(runner_and_tokens(Some(&wsl), false), (Some(wsl.clone()), TokensAt::Here), "a runner of this system uses its tokens");
        assert_eq!(runner_and_tokens(None, false), (None, TokensAt::Here));
        assert!(holds_its_tokens(&through[1..]));
        assert!(!holds_its_tokens(&wsl[1..]) && !holds_its_tokens(&[]));
    }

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
    fn only_a_loan_that_was_handed_over_is_said_and_counted() {
        assert!(new_loan(true, 5, 4));
        assert!(!new_loan(true, 4, 4), "nothing more than it already had");
        assert!(!new_loan(false, 5, 4), "nobody holds its tokens");
        assert!(!new_loan(false, 4, 4));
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
