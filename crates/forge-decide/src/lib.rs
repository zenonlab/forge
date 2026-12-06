//! forge's PURE decisions: floors, eviction order, fingerprint, what the library cache leaves out, exit codes.
//! No I/O here: every input is a value, so every rule is tested without a machine.
#![forbid(unsafe_code)]

/// Exit codes, ONE table for every project (cargo's own code passes through otherwise).
/// WARNING: 4 and 6 are the codes the former compile-in-ram scripts used: callers keep working.
pub const REFUSED: i32 = 4;
pub const OVER_CEILING: i32 = 5;
pub const OVER_BUDGET: i32 = 6;
pub const CUT: i32 = 7;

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

/// File written in a build directory after each build: its mtime is "last built" for eviction.
pub const STAMP: &str = ".forge-last";
/// File of the library cache holding the fingerprint it was written under.
pub const CACHE_MARK: &str = ".forge-fingerprint";

#[cfg(test)]
mod tests {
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
}
