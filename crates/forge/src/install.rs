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

/// `forge --linux --install <binary> <folder>`: the Linux release binary into a folder of this machine's Linux, never one
/// older than its sources (the mark of the last whole release build, `write_release_seen`: its file is out of our reach).
pub(crate) fn install_linux(s: &Settings, binary: &str, folder: &str) -> i32 {
    let mut newest: Option<(u128, String)> = None;
    newest_source(Path::new("."), &source_ms, &mut newest);
    let words = forge_config::linux_install(s.runner.as_deref().unwrap_or_default(), &s.name, binary, folder);
    let stale = forge_decide::stale_install(0, forge_os::read_release_seen(&s.name), newest.as_ref().map(|(t, p)| (*t, p.as_str())));
    let done = words.and_then(|w| stale.map_or(Ok(w), Err)).and_then(|w| match std::process::Command::new(&w[0]).args(&w[1..]).status() {
        Ok(st) if st.success() => Ok(()),
        other => Err(format!("{} failed ({other:?})", w.join(" "))),
    });
    match done {
        Ok(()) => {
            say(&format!("{binary} installed in {folder} (Linux)"));
            0
        }
        Err(why) => {
            say(&format!("--install: {why}"));
            REFUSED
        }
    }
}

/// When a file was written, in milliseconds since the epoch.
fn source_ms(m: std::io::Result<std::fs::Metadata>) -> Option<u128> {
    m.and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis())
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
    let mut newest: Option<(u128, String)> = None;
    newest_source(Path::new("."), &source_ms, &mut newest);
    if let Some(why) = forge_decide::stale_install(source_ms(std::fs::metadata(&built)).unwrap_or(0), forge_os::read_release_seen(&s.name), newest.as_ref().map(|(t, p)| (*t, p.as_str()))) {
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
    if binary == forge_decide::DOOR && !set_cargo_door(&dest) {
        return REFUSED;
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

/// The user's cargo config: its path, and its text (`None` when there is none yet).
fn cargo_config() -> (Option<PathBuf>, Option<String>) {
    let p = forge_decide::cargo_home(std::env::var_os("CARGO_HOME"), std::env::home_dir()).map(|h| h.join("config.toml"));
    let text = p.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    (p, text)
}

/// The one refusal of the door: said, and the install answers it.
fn door_not_set(why: &str) -> bool {
    say(&format!("--install: {why}: the door is not set"));
    false
}

/// Writes the door just installed into the cargo config (`forge_decide::with_door`), whole aside then renamed: cargo
/// reads this file at every call. WARNING: an existing file that cannot be read is never replaced.
fn set_cargo_door(door: &Path) -> bool {
    let (Some(p), text) = cargo_config() else {
        return door_not_set("no cargo home (CARGO_HOME, home folder)");
    };
    if text.is_none() && p.exists() {
        return door_not_set(&format!("{} unreadable", p.display()));
    }
    let door = std::path::absolute(door).unwrap_or_else(|_| door.to_path_buf());
    let part = p.with_extension("toml.forge-part");
    let set = forge_decide::with_door(&text.unwrap_or_default(), &door.to_string_lossy()).and_then(|t| std::fs::write(&part, t).and_then(|()| std::fs::rename(&part, &p)).map_err(|e| e.to_string()));
    match set {
        Ok(()) => println!("forge: a cargo outside forge is now refused ({})", p.display()),
        Err(e) => say(&format!("--install: {}: the door is not set: {e}", p.display())),
    }
    door_is_set()
}

/// Is a cargo outside forge refused for this user?
pub(crate) fn door_is_set() -> bool {
    cargo_config().1.as_deref().is_some_and(forge_decide::door_set)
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
