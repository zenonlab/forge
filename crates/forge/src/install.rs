//! `forge --install` and `forge --fill-machine`: what forge puts on this machine (binary, mirrors, machine file).
use super::*;

/// `forge --fill-machine <file>`: completes a machine file with the off value of every optional key it lacks
/// (`forge_config::fill_machine`, the ONE list), says which, refuses by name a missing required key. Written
/// whole aside then renamed: the RAM disk's service reads this file every minute, never a half-written one.
pub(crate) fn fill_machine_file(p: &Path) -> i32 {
    let text = match std::fs::read_to_string(p) {
        Ok(t) => t,
        Err(e) => {
            say(&format!("--fill-machine: {} unreadable: {e}", p.display()));
            return REFUSED;
        }
    };
    let filled = match forge_config::fill_machine(&text) {
        Ok(x) => x,
        Err(e) => {
            say(&format!("--fill-machine: {}: {e}", p.display()));
            return REFUSED;
        }
    };
    let said = filled.said();
    if said.is_empty() {
        println!("{}: every key written", p.display());
        return 0;
    }
    let part = p.with_extension("conf.forge-part");
    if let Err(e) = std::fs::write(&part, filled.text).and_then(|()| std::fs::rename(&part, p)) {
        say(&format!("--fill-machine: {} not written: {e}", p.display()));
        return REFUSED;
    }
    for l in said {
        say(&format!("{}: {l}", p.display()));
    }
    0
}

/// `forge --install <binary> <folder>`: copies `<target>/release/<binary>` (exe suffix of this OS) into
/// `<folder>`, the installed one renamed aside first, then removes EVERY old copy the OS lets go of and
/// says which it kept (held by a running process). Born 2026-12-10: 7 copies piled up in a release folder,
/// each install was a hand rename. WARNING: never overwrite in place (Windows refuses a running exe).
pub(crate) fn install(s: &Settings, binary: &str, folder: &Path) -> i32 {
    let file = format!("{binary}{}", std::env::consts::EXE_SUFFIX);
    let built = Path::new(&s.target).join("release").join(&file);
    if !built.is_file() {
        say(&format!("--install: {} not built (forge build --release first)", built.display()));
        return REFUSED;
    }
    if !folder.is_dir() {
        say(&format!("--install: no folder {}", folder.display()));
        return REFUSED;
    }
    let ms = |m: std::io::Result<std::fs::Metadata>| m.and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis());
    let mut newest: Option<(u128, String)> = None;
    newest_source(Path::new("."), &ms, &mut newest);
    if let Some(why) = forge_decide::stale_install(ms(std::fs::metadata(&built)).unwrap_or(0), forge_os::read_release_seen(&s.name), newest.as_ref().map(|(t, p)| (*t, p.as_str()))) {
        say(&format!("--install: {why}"));
        return REFUSED;
    }
    let dest = folder.join(&file);
    if dest.exists() {
        let tag = format!("{}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0), std::process::id());
        if let Err(e) = std::fs::rename(&dest, folder.join(forge_decide::aside_name(&file, &tag))) {
            say(&format!("--install: {} not renamed aside: {e}", dest.display()));
            return REFUSED;
        }
    }
    if let Err(e) = std::fs::copy(&built, &dest) {
        say(&format!("--install: copy to {} failed: {e}", dest.display()));
        return REFUSED;
    }
    // ⚠️ The machine file beside the binary is completed BY THE BINARY JUST INSTALLED (it knows its own keys,
    // the forge running this install may be older): binary and file change together, never one without the other.
    let machine = folder.join(MACHINE_FILE);
    if binary == "forge" && machine.is_file() {
        match std::process::Command::new(&dest).arg("--fill-machine").arg(&machine).status() {
            Ok(st) if st.success() => {}
            other => {
                say(&format!("--install: {} installed, but {} not completed ({other:?}): every build would be refused", dest.display(), machine.display()));
                return REFUSED;
            }
        }
    }
    let names: Vec<String> = std::fs::read_dir(folder)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let (mut removed, mut kept) = (0, Vec::new());
    for old in forge_decide::old_copies(&file, &names) {
        match std::fs::remove_file(folder.join(&old)) {
            Ok(()) => removed += 1,
            Err(e) => kept.push(format!("{old} ({e})")),
        }
    }
    println!("forge: installed {}; {removed} old cop(ies) removed", dest.display());
    if !kept.is_empty() {
        println!("forge: kept, still held: {}", kept.join(", "));
    }
    refresh_mirrors(folder, &file, &dest)
}

/// Every mirror declared beside the install (`forge_decide::MIRRORS_FILE`) that keeps `file` ends with the same bytes
/// as `dest`: refreshed by its own command when it differs, checked again after. 2026-12-20: the service's protected
/// copy of forge stayed stale until a hand-run reinstall; its event log said so and nobody read it.
/// WARNING: never skip the check after the refresh (a refresh that fails quietly is the same silence).
pub(crate) fn refresh_mirrors(folder: &Path, file: &str, dest: &Path) -> i32 {
    let listed = folder.join(forge_decide::MIRRORS_FILE);
    let Ok(text) = std::fs::read_to_string(&listed) else { return 0 };
    let mirrors = match forge_decide::parse_mirrors(&text) {
        Ok(m) => m,
        Err(e) => {
            say(&format!("--install: {e} ({})", listed.display()));
            return REFUSED;
        }
    };
    let mine = std::fs::read(dest).unwrap_or_default();
    for m in mirrors {
        let copy = Path::new(&m.folder).join(file);
        let same = || std::fs::read(&copy).is_ok_and(|b| b == mine);
        let mut refreshed = false;
        while let Some(run) = forge_decide::mirror_step(copy.is_file(), same(), refreshed) {
            if !run {
                say(&format!("--install: MIRROR STALE: {} differs from {} after its refresh ({})", copy.display(), dest.display(), listed.display()));
                return REFUSED;
            }
            println!("forge: refreshing the mirror {} ({} {})", copy.display(), m.program, m.args.join(" "));
            let st = std::process::Command::new(&m.program).args(&m.args).stdin(std::process::Stdio::null()).status();
            if !st.as_ref().is_ok_and(|s| s.success()) {
                say(&format!("--install: the refresh of {} failed ({st:?})", copy.display()));
            }
            refreshed = true;
        }
    }
    0
}
