//! The park: idle build directories kept on the disk, what is written there and what leaves it.

use crate::{BUILDING, cache_leaves_out};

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

#[cfg(test)]
mod park_tests {
    use super::*;
    use crate::{CACHE_MARK, STAMP};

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

/// What the park writes and evicts, proven against a brute force on thousands of drawn cases (operator 2026-12-20:
/// « never a regression on lost time »): the park never rewrites a file it already holds (lost SSD writes and a
/// full recompile), never misses one that changed, and evicts the fewest, oldest-first. Seen red: `sync_plan`
/// comparing the size alone (a file rewritten with the same size kept stale in the park).
#[cfg(test)]
mod park_brute_force_tests {
    use super::*;
    use crate::{Mirror, mirror_step, parse_mirrors};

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
