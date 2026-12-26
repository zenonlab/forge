//! Known flaws of third-party libraries (`stack flaws`, F33): what `cargo-deny` said, and when to look again. Pure.

/// What `cargo-deny` is asked, in the folder of the project's lock. The project's own `deny.toml` holds the accepted
/// ones, each with its reason (`[advisories] ignore`): no second list here.
pub const ASK: [&str; 5] = ["--log-level", "error", "check", "--hide-inclusion-graph", "advisories"];

/// A look younger than this and clean is not made again: advisories appear without any change of ours, one look a day.
const LOOK_AGAIN_S: u64 = 86_400;
/// A look older than this protects nothing any more: said as a red, never as a green.
const LOOK_LOST_S: u64 = 7 * 86_400;

/// One line per known flaw `cargo-deny` named, with its own remedy. `code` = its exit code (`None` = killed).
/// WARNING: an answer that names no flaw and is not 0 could not judge: it is a line too, never a silent green.
pub fn flaws(code: Option<i32>, said: &str) -> Vec<String> {
    if code == Some(0) {
        return Vec::new();
    }
    let after = |l: &str, key: &str| l.split_once(key).map(|(_, v)| v.trim().to_string());
    let mut found: Vec<String> = Vec::new();
    let mut what = String::new();
    for l in said.lines() {
        if let Some(t) = l.strip_prefix("error[").and_then(|t| t.split_once("]: ")) {
            what = t.1.trim().to_string();
        } else if let Some(id) = after(l, "\u{251c} ID: ") {
            found.push(format!("{id}: {what}"));
        } else if let (Some(s), Some(last)) = (after(l, "\u{251c} Solution: "), found.last_mut()) {
            last.push_str(&format!(" ({s})"));
        }
    }
    if found.is_empty() {
        let last = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no answer").trim();
        found.push(format!("known flaws not judged ({last})"));
    }
    found
}

/// Why a publication is refused: a flaw still known, or not judged.
pub fn flaws_refusal(known: &[String]) -> Option<String> {
    (!known.is_empty()).then(|| format!("REFUSED: known flaws in the libraries (update them, or accept each in deny.toml with its reason):\n{}", known.join("\n")))
}

/// The kept answer of a look: its time, then its reds.
pub fn look_text(now_s: u64, reds: &[String]) -> String {
    std::iter::once(format!("looked {now_s}")).chain(reds.iter().map(|r| r.replace('\n', " "))).map(|l| l + "\n").collect()
}

fn looked(kept: Option<&str>) -> Option<(u64, Vec<String>)> {
    let mut lines = kept?.lines();
    let at = lines.next()?.strip_prefix("looked ")?.trim().parse().ok()?;
    Some((at, lines.map(String::from).collect()))
}

/// Is a new look owed? Never looked, a day old, or a red still there (repaired since, perhaps).
pub fn look_due(kept: Option<&str>, now_s: u64) -> bool {
    looked(kept).is_none_or(|(at, reds)| !reds.is_empty() || now_s.saturating_sub(at) >= LOOK_AGAIN_S)
}

/// What the fleet says of the last look at `what`: its reds, or that nobody looks any more.
pub fn look_gaps(kept: Option<&str>, now_s: u64, what: &str) -> Vec<String> {
    match looked(kept) {
        None => vec![format!("{what}: never looked for (the first look starts now)")],
        Some((at, _)) if now_s.saturating_sub(at) >= LOOK_LOST_S => {
            vec![format!("{what}: not looked for in {} days: the daily look no longer runs", (now_s - at) / 86_400)]
        }
        Some((_, reds)) => reds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: &str = "error[vulnerability]: Parsing can overflow the stack\n    \u{250c}\u{2500} Cargo.lock:131:1\n    \u{251c} ID: RUSTSEC-2026-0650\n    \u{251c} Solution: Upgrade to >=1.0.157\nerror[unmaintained]: chrono is unmaintained\n    \u{251c} ID: RUSTSEC-2026-0543\n    \u{251c} Solution: No safe upgrade is available!\n";

    #[test]
    fn every_known_flaw_is_named_with_its_remedy_and_an_unreadable_answer_is_red() {
        let named = flaws(Some(1), SAID);
        assert_eq!(named, ["RUSTSEC-2026-0650: Parsing can overflow the stack (Upgrade to >=1.0.157)", "RUSTSEC-2026-0543: chrono is unmaintained (No safe upgrade is available!)"]);
        assert!(flaws(Some(0), "").is_empty());
        assert_eq!(flaws(Some(1), "x\nfailed to fetch the base\n\n"), ["known flaws not judged (failed to fetch the base)"]);
        assert_eq!(flaws(None, ""), ["known flaws not judged (no answer)"]);
    }

    #[test]
    fn a_publication_is_refused_on_a_flaw_and_only_then() {
        assert_eq!(flaws_refusal(&[]), None);
        let r = flaws_refusal(&["RUSTSEC-1: x".into(), "RUSTSEC-2: y".into()]).unwrap();
        assert!(r.starts_with("REFUSED: known flaws") && r.ends_with("\nRUSTSEC-1: x\nRUSTSEC-2: y"), "{r}");
    }

    #[test]
    fn a_look_is_made_once_a_day_again_while_red_and_a_lost_one_is_said() {
        let clean = look_text(1_000_000, &[]);
        let red = look_text(1_000_000, &["nekora: RUSTSEC-1\nx".into()]);
        assert!(look_due(None, 5) && look_due(Some("garbage"), 5));
        assert!(!look_due(Some(&clean), 1_000_000 + 86_399) && look_due(Some(&clean), 1_000_000 + 86_400));
        assert!(look_due(Some(&red), 1_000_001), "a red is looked at again: it may be repaired");
        assert_eq!(look_gaps(Some(&red), 1_000_001, "x"), ["nekora: RUSTSEC-1 x"]);
        assert!(look_gaps(Some(&clean), 1_000_000 + 7 * 86_400 - 1, "x").is_empty());
        assert!(look_gaps(Some(&clean), 1_000_000 + 7 * 86_400, "x")[0].contains("x: not looked for in 7 days"));
        assert!(look_gaps(None, 5, "x")[0].contains("x: never looked for"));
    }
}
