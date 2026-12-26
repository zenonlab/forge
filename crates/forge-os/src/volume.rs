//! Do two existing paths live on the same volume? What a second copy must know: on the same one it protects nothing.
use std::path::Path;

/// The volume of an existing path, links followed: the device number on Unix, the drive or share on Windows.
#[cfg(unix)]
fn volume(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| m.dev())
}

#[cfg(windows)]
fn volume(p: &Path) -> Option<std::ffi::OsString> {
    std::fs::canonicalize(p).ok()?.components().next().map(|c| c.as_os_str().to_ascii_lowercase())
}

/// `true` when both are read and equal; a path that cannot be read shares nothing (its own failure says it).
/// Known, not seen: two partitions of one physical disk.
pub fn same_volume(a: &Path, b: &Path) -> bool {
    volume(a).is_some_and(|v| Some(v) == volume(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_shares_its_volume_with_its_parent_and_an_absent_path_with_nothing() {
        let t = std::env::temp_dir();
        assert!(same_volume(&t, &std::fs::canonicalize(&t).unwrap()));
        assert!(!same_volume(&t, &t.join("no-such-path-1d7")) && !same_volume(&t.join("no-such-path-1d7"), &t.join("no-such-path-1d7")));
        #[cfg(target_os = "linux")]
        assert!(!same_volume(Path::new("/proc"), Path::new("/dev")));
    }
}
