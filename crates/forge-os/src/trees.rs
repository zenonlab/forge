//! A build directory as a tree: what a build recompiled, sizes, parking, eviction, and the hold a build keeps on it.

use super::*;

/// The record folders of a profile's units, wherever this cargo keeps them: `.fingerprint/<unit>` (up to cargo 1.99),
/// `build/<package>/<hash>/fingerprint` (cargo 1.100). WARNING: a layout missing here reads as « nothing rebuilt », and
/// the project's need is then never measured (2026-12-23: weeks of one job on a 12-core machine).
fn unit_records(profile: &Path) -> Vec<PathBuf> {
    let folders = |d: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
    };
    let mut units = folders(&profile.join(".fingerprint"));
    let by_hash = folders(&profile.join("build")).into_iter().flat_map(|package| folders(&package));
    units.extend(by_hash.map(|unit| unit.join("fingerprint")).filter(|record| record.is_dir()));
    units
}

/// What a build recompiled, read from cargo's own record: one folder per unit (crate, build script, `unit_records`) in
/// each profile of the target (`<profile>`, `<triple>/<profile>`); a unit was rebuilt when a file of its folder was
/// written at or after `since`. Returns `(profile folder, rebuilt, units)`, profiles with no
/// unit left out. WARNING: never the folder's own date: Windows does not move it when a file inside is rewritten.
/// The proof of « compile only what is needed » (operator 2026-12-20): every build says it, nobody has to ask.
pub fn rebuilt_units(target: &Path, since: std::time::SystemTime) -> Vec<(String, usize, usize)> {
    // An unreadable unit folder yields no file, so it is never counted as rebuilt.
    let fresh = |unit: &Path| {
        std::fs::read_dir(unit).into_iter().flatten().flatten().any(|f| f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t >= since))
    };
    let mut out = Vec::new();
    let mut look = |profile: &Path, name: String| {
        let units = unit_records(profile);
        if !units.is_empty() {
            out.push((name, units.iter().filter(|u| fresh(u)).count(), units.len()));
        }
    };
    let Ok(rd) = std::fs::read_dir(target) else { return out };
    for e in rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        let n = e.file_name().to_string_lossy().into_owned();
        look(&e.path(), n.clone());
        if let Ok(inner) = std::fs::read_dir(e.path()) {
            for i in inner.flatten().filter(|i| i.file_type().is_ok_and(|t| t.is_dir())) {
                look(&i.path(), format!("{n}/{}", i.file_name().to_string_lossy()));
            }
        }
    }
    out.sort();
    out
}

/// Bytes under `p` (symbolic links not followed), skipping relative paths `skip` refuses.
pub fn tree_bytes(p: &Path, skip: &dyn Fn(&str) -> bool) -> u64 {
    fn walk(root: &Path, d: &Path, skip: &dyn Fn(&str) -> bool, total: &mut u64) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
            if skip(&rel) {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(root, &path, skip, total),
                Ok(t) if t.is_file() => *total += e.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    let mut t = 0;
    walk(p, p, skip, &mut t);
    t
}

/// Copies the tree `from` into `to` (created), skipping relative paths `skip` refuses, keeping
/// modification times (cargo judges freshness by them: a copy with new times would rebuild everything).
pub fn copy_tree(from: &Path, to: &Path, skip: &dyn Fn(&str) -> bool) -> Result<u64, String> {
    fn walk(root: &Path, d: &Path, to: &Path, skip: &dyn Fn(&str) -> bool, n: &mut u64) -> Result<(), String> {
        std::fs::create_dir_all(to).map_err(|e| format!("{} ({e})", to.display()))?;
        for e in std::fs::read_dir(d).map_err(|e| format!("{} ({e})", d.display()))?.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
            if skip(&rel) {
                continue;
            }
            let dest = to.join(e.file_name());
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(root, &path, &dest, skip, n)?,
                Ok(t) if t.is_file() => {
                    *n += std::fs::copy(&path, &dest).map_err(|e| format!("{} ({e})", path.display()))?;
                    if let Ok(m) = std::fs::metadata(&path).and_then(|m| m.modified()) {
                        let _ = File::options().write(true).open(&dest).and_then(|f| f.set_modified(m));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    let mut n = 0;
    walk(from, from, to, skip, &mut n)?;
    Ok(n)
}

/// Every file under `root` that `skip` keeps, as `forge_decide::sync_plan` compares them (relative path with
/// `/`, size, modification time in ns). An unreadable entry is left out (it is then copied again, never lost).
pub fn list_tree(root: &Path, skip: &dyn Fn(&str) -> bool) -> Vec<forge_decide::Listed> {
    fn walk(root: &Path, d: &Path, skip: &dyn Fn(&str) -> bool, out: &mut Vec<forge_decide::Listed>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if skip(&rel) {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(root, &path, skip, out),
                Ok(t) if t.is_file() => {
                    if let Ok(m) = e.metadata() {
                        let ns = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                        out.push((rel, m.len(), ns));
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, skip, &mut out);
    out
}

/// What one `sync_tree` did: files and bytes written, files deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Synced {
    pub files: u64,
    pub bytes: u64,
    pub deleted: u64,
    /// Bytes the parked tree holds once in step (what the park keeps for this project).
    pub kept: u64,
}

/// Makes `to` the copy of `from` (what `skip` keeps), writing ONLY what `forge_decide::sync_plan` says is
/// absent or changed, times kept (cargo judges freshness by them). A file is written beside and renamed in, so
/// a copy cut halfway never leaves a truncated artifact that looks fresh. Same code on every system (std only).
pub fn sync_tree(from: &Path, to: &Path, skip: &dyn Fn(&str) -> bool) -> Result<Synced, String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{} ({e})", to.display()))?;
    let source = list_tree(from, skip);
    let (copy, delete) = forge_decide::sync_plan(&source, &list_tree(to, skip));
    let mut done = Synced { files: 0, bytes: 0, deleted: 0, kept: source.iter().map(|(_, s, _)| s).sum() };
    for rel in &copy {
        let (src, dst) = (from.join(rel), to.join(rel));
        if let Some(dir) = dst.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{} ({e})", dir.display()))?;
            for up in std::path::Path::new(rel).ancestors().skip(1) {
                same_owner(&from.join(up), &to.join(up));
            }
        }
        let part = dst.with_file_name(format!("{}.forge-part", dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        done.bytes += std::fs::copy(&src, &part).map_err(|e| format!("{} ({e})", src.display()))?;
        if let Ok(m) = std::fs::metadata(&src).and_then(|m| m.modified()) {
            File::options().write(true).open(&part).and_then(|f| f.set_modified(m)).map_err(|e| format!("{} ({e})", part.display()))?;
        }
        same_owner(&src, &part);
        std::fs::rename(&part, &dst).map_err(|e| format!("{} ({e})", dst.display()))?;
        done.files += 1;
    }
    for rel in &delete {
        if std::fs::remove_file(to.join(rel)).is_ok() {
            done.deleted += 1;
        }
    }
    Ok(done)
}

/// Unix: what the park holds belongs to the owner of what it copies. The Linux evictor runs as root (systemd
/// timer) while builds run as their user: a root-owned park could never be rewritten, trimmed or restored by the
/// user's own build. ⚠️ Best effort ON PURPOSE: a non-root caller cannot give a file away, and then the file is
/// its own, which is right; a park is never refused for an owner. Windows: files carry no such owner here.
pub fn same_owner(source: &Path, copy: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(source) {
            let _ = std::os::unix::fs::chown(copy, Some(m.uid()), Some(m.gid()));
        }
    }
    #[cfg(not(unix))]
    let _ = (source, copy);
}

/// Evicts a build directory; returns the bytes it held (counted before, never re-read from the disk), or
/// `Ok(None)` when a build holds its marker (`try_hold_building`): then NOTHING is deleted.
pub fn remove_tree(p: &Path) -> Result<Option<u64>, String> {
    remove_tree_with(p, &mut |_| {})
}

/// `remove_tree`, running `before` on the directory once its marker is LOCKED and before anything is deleted:
/// the one place a build directory is parked (`sync_tree`), so a build can never start in it mid-copy.
pub fn remove_tree_with(p: &Path, before: &mut dyn FnMut(&Path)) -> Result<Option<u64>, String> {
    let marker = p.join(forge_decide::BUILDING);
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&marker).map_err(|e| format!("{} ({e})", marker.display()))?;
    match held.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(e)) => return Err(format!("{} ({e})", marker.display())),
    }
    before(p);
    let n = tree_bytes(p, &|_| false);
    let rd = std::fs::read_dir(p).map_err(|e| format!("{} ({e})", p.display()))?;
    for e in rd.flatten() {
        if e.file_name() == forge_decide::BUILDING {
            continue;
        }
        let q = e.path();
        let r = if e.file_type().map(|t| t.is_dir()).unwrap_or(false) { std::fs::remove_dir_all(&q) } else { std::fs::remove_file(&q) };
        r.map_err(|e| format!("{} ({e})", q.display()))?;
    }
    // 🛑 NE JAMAIS effacer la marque ni le dossier (spec/Building.tla, BuildingUnlink.cfg): a kernel lock belongs to
    // the FILE the path named. A build waiting on this marker would lock a removed file, and the next evictor,
    // creating a new marker, would lock it unopposed and empty that RUNNING build. The directory stays, empty but
    // for its marker (`only_marker`: never listed idle again); a build that waited finds it empty and rebuilds.
    drop(held);
    Ok(Some(n))
}

/// TRUE when `dir` holds nothing but its build marker (an evicted build directory, kept for its marker): nothing
/// left to evict. A missing or unreadable directory is FALSE (said by whoever reads it).
pub fn only_marker(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| rd.flatten().all(|e| e.file_name() == forge_decide::BUILDING))
}

/// A build's hold on its build directory, kept for the build's whole life (dropped = released, also when forge dies:
/// the KERNEL's file lock, never a pid file).
pub struct Building {
    _file: File,
}

/// Locks `dir`'s marker (`forge_decide::BUILDING`) for a build, never waiting: `Ok(None)` = another build of this
/// project, or an evictor, holds it. Every evictor (`remove_tree`, the Windows RAM disk service) only deletes a directory
/// whose marker it could lock: a build in progress is NEVER evicted, by forge for another project or by anyone else.
pub fn try_hold_building(dir: &Path) -> Result<Option<Building>, String> {
    let (marker, f) = open_marker(dir)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(Building { _file: f })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("REFUSED: lock {} ({e})", marker.display())),
    }
}

/// THE TRINITY, rule 3: `try_hold_building`, waiting for the holder to end (the kernel wakes the waiting thread), never
/// longer than `limit`: `Ok(None)` = the limit came first, the caller gives up and exits.
pub fn hold_building_within(dir: &Path, limit: std::time::Duration) -> Result<Option<Building>, String> {
    let (marker, f) = open_marker(dir)?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f.lock().map(|()| Building { _file: f }));
    });
    match rx.recv_timeout(limit) {
        Ok(held) => held.map(Some).map_err(|e| format!("REFUSED: lock {} ({e})", marker.display())),
        Err(_) => Ok(None),
    }
}

fn open_marker(dir: &Path) -> Result<(PathBuf, File), String> {
    let marker = dir.join(forge_decide::BUILDING);
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&marker).map_err(|e| format!("REFUSED: {} ({e})", marker.display()))?;
    Ok((marker, f))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit counts as rebuilt by the date of a FILE in its folder, in a profile or a triple's profile.
    #[test]
    fn a_build_counts_the_units_it_rebuilt_per_profile() {
        let t = std::env::temp_dir().join(format!("forge-rebuilt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for (unit, new) in [("debug/.fingerprint/a-1", true), ("debug/.fingerprint/b-2", false), ("debug/.fingerprint/c-3", false), ("x86/release/.fingerprint/d-4", true)] {
            let d = t.join(unit);
            std::fs::create_dir_all(&d).unwrap();
            let f = std::fs::File::create(d.join("lib-x")).unwrap();
            if !new {
                f.set_modified(old).unwrap();
            }
        }
        std::fs::create_dir_all(t.join("debug/deps")).unwrap();
        let since = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        assert_eq!(rebuilt_units(&t, since), [("debug".to_string(), 1, 3), ("x86/release".to_string(), 1, 1)]);
        assert!(rebuilt_units(&t.join("none"), since).is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }

    /// Cargo 1.100 keeps a unit's record under `build/<package>/<hash>/fingerprint`: read like the older place, and a
    /// build script's output beside it is no unit.
    #[test]
    fn a_unit_is_counted_wherever_this_cargo_keeps_its_record() {
        let t = std::env::temp_dir().join(format!("forge-records-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for (unit, new) in [("debug/build/a/1/fingerprint", true), ("debug/build/a/2/fingerprint", false), ("debug/build/b/3/fingerprint", true), ("x86/release/build/c/4/fingerprint", false)] {
            let d = t.join(unit);
            std::fs::create_dir_all(&d).unwrap();
            let f = std::fs::File::create(d.join("lib-x")).unwrap();
            if !new {
                f.set_modified(old).unwrap();
            }
        }
        std::fs::create_dir_all(t.join("debug/build/a/1/out")).unwrap();
        std::fs::create_dir_all(t.join("debug/build/old-5/out")).unwrap();
        let since = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        assert_eq!(rebuilt_units(&t, since), [("debug".to_string(), 2, 3), ("x86/release".to_string(), 0, 1)]);
        let _ = std::fs::remove_dir_all(&t);
    }

    /// A target's size is the files of ITS tree only: a neighbour on the same drive never counts.
    #[test]
    fn a_targets_size_counts_its_own_tree_only() {
        let t = std::env::temp_dir().join(format!("forge-tree-mb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("own/debug")).unwrap();
        std::fs::create_dir_all(t.join("neighbour")).unwrap();
        std::fs::write(t.join("own/debug/a"), vec![0u8; 2 * 1024 * 1024]).unwrap();
        std::fs::write(t.join("neighbour/b"), vec![0u8; 3 * 1024 * 1024]).unwrap();
        assert_eq!(tree_mb(&t.join("own")), 2);
        assert_eq!(tree_mb(&t.join("none")), 0);
        let _ = std::fs::remove_dir_all(&t);
    }

    /// A park writes a tree once, then only what changed; times are kept (cargo trusts them); what the source
    /// lost is deleted. Real files, std only: the same on every system the CI runs.
    #[test]
    fn a_park_writes_only_what_changed_and_keeps_times() {
        let d = std::env::temp_dir().join(format!("forge-park-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (from, to) = (d.join("from"), d.join("to"));
        std::fs::create_dir_all(from.join("debug/deps")).unwrap();
        std::fs::create_dir_all(from.join("debug/incremental")).unwrap();
        std::fs::write(from.join("debug/deps/a.rlib"), [1u8; 100]).unwrap();
        std::fs::write(from.join("debug/deps/b.rlib"), [2u8; 50]).unwrap();
        std::fs::write(from.join("debug/incremental/x"), [3u8; 70]).unwrap();
        let skip = |r: &str| forge_decide::park_leaves_out(r);
        let first = super::sync_tree(&from, &to, &skip).unwrap();
        assert_eq!((first.files, first.bytes), (2, 150), "the first park missed a file or kept incremental");
        let t = |p: &std::path::Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(t(&from.join("debug/deps/a.rlib")), t(&to.join("debug/deps/a.rlib")), "a parked file lost its time");
        assert_eq!(super::sync_tree(&from, &to, &skip).unwrap(), super::Synced { files: 0, bytes: 0, deleted: 0, kept: 150 }, "an unchanged tree was written again");
        std::fs::write(from.join("debug/deps/b.rlib"), [9u8; 60]).unwrap();
        std::fs::remove_file(from.join("debug/deps/a.rlib")).unwrap();
        assert_eq!(super::sync_tree(&from, &to, &skip).unwrap(), super::Synced { files: 1, bytes: 60, deleted: 1, kept: 60 });
        assert!(!to.join("debug/deps/a.rlib").exists() && !to.join("debug/incremental").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Unix: a parked file and its folders keep the owner (user AND group) of what they copy, so the root evictor
    /// never leaves the user's build a park it cannot rewrite. A non-root run proves the path and the group; the
    /// cross-user case needs root (the Linux evictor), proven on the machine.
    #[cfg(unix)]
    #[test]
    fn a_parked_file_keeps_the_owner_of_its_source() {
        use std::os::unix::fs::MetadataExt;
        let d = std::env::temp_dir().join(format!("forge-park-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (from, to) = (d.join("from"), d.join("to"));
        std::fs::create_dir_all(from.join("debug/deps")).unwrap();
        std::fs::write(from.join("debug/deps/a.rlib"), [1u8; 10]).unwrap();
        super::sync_tree(&from, &to, &|r| forge_decide::park_leaves_out(r)).unwrap();
        let who = |p: &std::path::Path| std::fs::metadata(p).map(|m| (m.uid(), m.gid())).unwrap();
        for rel in ["debug/deps/a.rlib", "debug/deps", "debug", ""] {
            assert_eq!(who(&from.join(rel)), who(&to.join(rel)), "{rel:?} changed owner in the park");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A build directory whose marker a build holds is NEVER touched by an eviction; once released it is emptied but
    /// for its marker, which stays (spec/Building.tla). Red on a sabotage: the lock not tried (a build's files deleted
    /// under it), or the marker removed (a build waiting on it would lock a removed file).
    #[test]
    fn a_directory_a_build_holds_is_never_evicted_and_an_idle_one_goes_whole() {
        let d = std::env::temp_dir().join(format!("forge-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("debug/deps")).unwrap();
        std::fs::write(d.join("debug/deps/a.rlib"), [0u8; 1000]).unwrap();
        let held = super::try_hold_building(&d).unwrap().expect("a free directory");
        assert_eq!(super::remove_tree(&d), Ok(None), "a held directory was evicted");
        assert!(d.join("debug/deps/a.rlib").exists(), "a held directory lost a file");
        drop(held);
        assert_eq!(super::remove_tree(&d), Ok(Some(1000)));
        assert!(d.join(forge_decide::BUILDING).is_file() && super::only_marker(&d), "emptied, its marker kept");
        // A directory left by a forge older than the marker (never held) is idle too, and is emptied.
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::create_dir_all(d.join("debug")).unwrap();
        std::fs::write(d.join("debug/b.rlib"), [0u8; 10]).unwrap();
        assert!(!super::only_marker(&d), "a directory with content is not empty");
        assert_eq!(super::remove_tree(&d), Ok(Some(10)), "a directory without a marker was not evicted");
        assert!(super::only_marker(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// spec/Building.tla, BuildingUnlink.cfg: the marker an evictor locked is the same FILE a build waiting on it
    /// gets, before and after the eviction: a later evictor's try then finds it held. Sabotage: removing the marker.
    #[test]
    fn a_build_waiting_on_an_eviction_holds_the_marker_every_later_evictor_tries() {
        let d = std::env::temp_dir().join(format!("forge-evict-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("debug")).unwrap();
        std::fs::write(d.join("debug/a.rlib"), [0u8; 10]).unwrap();
        // The build opened the marker before the evictor ran (it waits on it, here: holds it after the eviction).
        let early = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(d.join(forge_decide::BUILDING)).unwrap();
        assert_eq!(super::remove_tree(&d), Ok(Some(10)));
        early.lock().unwrap();
        std::fs::write(d.join("made-by-the-build"), b"x").unwrap();
        assert_eq!(super::remove_tree(&d), Ok(None), "a later evictor emptied the build that had waited");
        assert!(d.join("made-by-the-build").is_file());
        drop(early);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A build waits for its project's directory a bounded time, and starts as soon as the holder ends.
    #[test]
    fn a_wait_for_a_build_directory_ends_at_its_limit_or_with_its_holder() {
        let d = std::env::temp_dir().join(format!("forge-hold-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let held = super::try_hold_building(&d).unwrap().expect("a free directory");
        assert!(super::try_hold_building(&d).unwrap().is_none(), "held");
        assert!(super::hold_building_within(&d, std::time::Duration::from_millis(200)).unwrap().is_none(), "never past its limit");
        drop(held);
        assert!(super::hold_building_within(&d, std::time::Duration::from_secs(5)).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
}
