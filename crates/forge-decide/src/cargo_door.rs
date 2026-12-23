//! A cargo started OUTSIDE forge is refused by cargo itself: the user's cargo config names `DOOR` as
//! `build.rustc-wrapper`, so whoever starts cargo (a script, an editor, a person), the compiler never runs. forge
//! hands its own builds an empty `RUSTC_WRAPPER`, which cargo documents as « no wrapper »: they pay nothing.
//! Linux keeps its wrapper of `/usr/bin/cargo` (tools/cargo-lock.sh), which TAKES a place instead of refusing.
use std::ffi::OsString;
use std::path::PathBuf;

/// The program cargo runs instead of the compiler, installed beside forge.
pub const DOOR: &str = "cargo-through-forge";

/// The environment variable by which forge lifts the door for its own builds.
pub const WRAPPER_VAR: &str = "RUSTC_WRAPPER";

/// What the door says, whole: the way out is in the refusal.
pub const DOOR_REFUSAL: &str = "cargo REFUSED: this build did not go through forge, so nothing counts its memory or its cores. Run `forge <the same cargo arguments>` in a project that has a forge.conf (`stack install` writes one)";

/// Does cargo only ASK the compiler something (its version, its targets)? `cargo metadata`, `tree`, `update` do.
/// WARNING: closed, never « anything that does not look like a build »: an unknown call is refused.
pub fn only_asks(compiler_args: &[String]) -> bool {
    let has = |w: &str| compiler_args.iter().any(|a| a == w || a.strip_prefix(w).is_some_and(|r| r.starts_with('=')));
    !has("--emit") && (has("--print") || has("-vV") || has("-V") || has("--version"))
}

/// The folder of the user's cargo config, as cargo finds it: `CARGO_HOME`, else `.cargo` of the home folder.
pub fn cargo_home(cargo_home: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    cargo_home.filter(|c| !c.is_empty()).map(PathBuf::from).or_else(|| home.map(|h| h.join(".cargo")))
}

/// The value of `build.rustc-wrapper` in a cargo config (`[build]` section or dotted key), comments ignored.
fn wrapper_of(config: &str) -> Option<&str> {
    let mut section = "";
    config.lines().map(str::trim).find_map(|l| {
        if l.starts_with('[') {
            section = l;
            return None;
        }
        let (key, value) = l.split_once('=')?;
        let named = match key.trim() {
            "rustc-wrapper" => section.starts_with("[build]"),
            "build.rustc-wrapper" => section.is_empty(),
            _ => false,
        };
        named.then_some(value.trim())
    })
}

/// Does this cargo config refuse a build outside forge?
pub fn door_set(config: &str) -> bool {
    wrapper_of(config).is_some_and(|v| v.contains(DOOR))
}

/// The config with the door in it; an unchanged text when it is there already. A wrapper of someone else is never
/// overwritten: refused by name. `door` is written with `/`, which Windows takes and TOML never escapes.
pub fn with_door(config: &str, door: &str) -> Result<String, String> {
    match wrapper_of(config) {
        Some(v) if v.contains(DOOR) => return Ok(config.to_string()),
        Some(v) => return Err(format!("build.rustc-wrapper already names {v}: remove it first, cargo takes only one")),
        None => {}
    }
    let line = format!("rustc-wrapper = \"{}\" # written by `forge --install {DOOR}`: a cargo outside forge is refused\n", door.replace('\\', "/"));
    let mut out = String::new();
    let mut done = false;
    for l in config.split_inclusive('\n') {
        out.push_str(l);
        if !done && l.trim_start().starts_with("[build]") {
            if !l.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&line);
            done = true;
        }
    }
    if !done {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("[build]\n");
        out.push_str(&line);
    }
    Ok(out)
}

/// What a machine says at session start: the door program is there and cargo no longer calls it. `None` = nothing to say.
pub fn door_gap(installed: bool, config: Option<&str>) -> Option<String> {
    (installed && !config.is_some_and(door_set)).then(|| format!("cargo outside forge is NOT refused: the cargo config no longer names {DOOR} (`forge --install {DOOR} <folder>` in forge)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_door_lets_a_question_through_and_never_a_build() {
        for q in [&["-vV"][..], &["-V"], &["--version"], &["-", "--crate-name", "___", "--print=file-names"], &["--print", "cfg"]] {
            assert!(only_asks(&a(q)), "{q:?}");
        }
        for b in [&["--crate-name", "x", "src/lib.rs", "--emit=dep-info,link"][..], &["--print", "cfg", "--emit", "link", "x.rs"], &["x.rs"], &[]] {
            assert!(!only_asks(&a(b)), "{b:?}");
        }
    }

    #[test]
    fn the_door_is_written_once_and_never_over_another_wrapper() {
        let had = "# mine\n[build]\ntarget-dir = \"/t/x\"\n\n[env]\nA = \"b\"\n";
        let got = with_door(had, "C\\bin\\cargo-through-forge.exe").unwrap();
        assert!(got.starts_with("# mine\n[build]\nrustc-wrapper = \"C/bin/cargo-through-forge.exe\""), "{got}");
        assert!(got.ends_with("target-dir = \"/t/x\"\n\n[env]\nA = \"b\"\n"), "{got}");
        assert!(door_set(&got) && !door_set(had));
        assert_eq!(with_door(&got, "elsewhere").unwrap(), got, "written once");
        for bare in ["", "[net]\nretry = 2", "[build]"] {
            assert!(door_set(&with_door(bare, "/b/cargo-through-forge").unwrap()), "{bare:?}");
        }
        assert!(with_door("[build]\nrustc-wrapper = \"sccache\"\n", "d").unwrap_err().contains("sccache"));
        assert!(with_door("build.rustc-wrapper = \"sccache\"\n", "d").is_err());
    }

    #[test]
    fn a_door_named_elsewhere_or_in_a_comment_is_not_set() {
        assert!(!door_set("[build]\n# rustc-wrapper = \"cargo-through-forge\"\n"));
        assert!(!door_set("[other]\nrustc-wrapper = \"cargo-through-forge\"\n"));
        assert!(!door_set("[build]\nrustc = \"cargo-through-forge\"\n"));
        assert!(door_set("build.rustc-wrapper = \"/b/cargo-through-forge\"\n"));
        assert!(!door_set("[env]\nbuild.rustc-wrapper = \"/b/cargo-through-forge\"\n"));
    }

    #[test]
    fn a_door_taken_out_of_the_config_is_said() {
        let set = "[build]\nrustc-wrapper = \"/b/cargo-through-forge\"\n";
        assert_eq!(door_gap(true, Some(set)), None);
        assert!(door_gap(true, Some("[build]\n")).unwrap().contains("NOT refused"));
        assert!(door_gap(true, None).is_some());
        assert_eq!(door_gap(false, None), None, "a machine that never had the door is told nothing");
    }

    #[test]
    fn the_cargo_config_is_where_cargo_looks() {
        assert_eq!(cargo_home(Some("/c".into()), Some("/h".into())), Some("/c".into()));
        assert_eq!(cargo_home(Some("".into()), Some("/h".into())), Some(PathBuf::from("/h").join(".cargo")));
        assert_eq!(cargo_home(None, None), None);
    }
}
