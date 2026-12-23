//! What a build recompiled, and whether it had anything to recompile (« compile only what is needed »).

/// How many units a build recompiled, `None` = nobody can say. A runner builds where forge cannot look (WSL): only its
/// own word counts (`rebuilt-units` of its report), never this machine's build directory, which it does not write.
pub fn rebuilt_count(units: &[(String, usize, usize)], reported: Option<u64>, runner: bool) -> Option<usize> {
    match reported {
        Some(n) => Some(usize::try_from(n).unwrap_or(usize::MAX)),
        None if runner || units.is_empty() => None,
        None => Some(units.iter().map(|u| u.1).sum()),
    }
}

/// The line every build ends with: what it recompiled (`rebuilt_count`), per profile when forge itself read cargo's
/// record (`forge_os::rebuilt_units`). Only profiles with a rebuilt unit are named; none rebuilt says so, with the
/// units it kept. Unknown is SAID, never « nothing » (2026-12-22: every WSL build read « 0 units up to date »).
pub fn rebuilt_line(units: &[(String, usize, usize)], count: Option<usize>, reported: bool) -> String {
    let named: Vec<String> = units.iter().filter(|u| u.1 > 0).map(|(p, r, t)| format!("{p} {r} of {t}")).collect();
    match count {
        None => "rebuilt: unknown (no cargo record here, and no rebuilt-units in a runner's report)".into(),
        Some(0) if reported => "rebuilt: nothing (said by the runner)".into(),
        Some(n) if reported => format!("rebuilt: {n} units (said by the runner)"),
        Some(0) => format!("rebuilt: nothing ({} units up to date)", units.iter().map(|u| u.2).sum::<usize>()),
        Some(_) => format!("rebuilt: {} units", named.join(", ")),
    }
}

/// TRUE when this build has nothing to recompile as far as forge can tell BEFORE it starts: the last successful build had
/// the same key, no source is newer than it saw, and its artifacts are still there. It then asks the door for its
/// IDLE need, never a whole compilation's (2026-12-22: `forge test` of binaries already built asked 3 858 MB, waited, and
/// a bench step was cut at 60 s). A wrong guess costs one turn, never a failure: the ceiling stops it and the full
/// need is asked (`idle_after_hit`).
pub fn nothing_to_rebuild(prev: Option<(&str, u128)>, key: &str, newest: Option<u128>, holds_artifacts: bool) -> bool {
    match (prev, newest) {
        (Some((was, at)), Some(newest)) => holds_artifacts && was == key && newest <= at,
        _ => false,
    }
}

/// Whether the artifacts of the last build can be there: its directory holds files, or the park holds them. A runner
/// keeps its own where forge cannot look: believed as long as every door job this project `needs` is held (`leased`,
/// `all_held`: the lease of its build zone IS the zone), a wrong guess then costs one turn (`idle_after_hit`). A lease gone
/// = the zone was given back: a full build is asked at once (2026-12-23: asked as idle, stopped, started again, 6 s lost
/// at each bench after a zone was given back).
pub fn artifacts_present(runner: bool, leased: bool, directory_empty: bool, parked: bool) -> bool {
    if runner { leased } else { !directory_empty || parked }
}

/// Every name of `needs` is among the door's jobs `held` now. No name = nothing to miss. `None` = the door could not be
/// read: believed held, a wrong guess costs one turn, never a failure (`artifacts_present`).
pub fn all_held(needs: &[String], held: Option<&[String]>) -> bool {
    held.is_none_or(|held| needs.iter().all(|n| held.contains(n)))
}

/// Does a green build speak for EVERY unit of its key? One that names its targets (`--test door`) leaves the others as they
/// were: remembered as the last build, it would vouch for a source they never saw (2026-12-23: the next whole build was
/// said « rebuilt without a change », and asked the memory of a build with nothing to compile).
pub fn speaks_for_its_key(args: &[String]) -> bool {
    let named = ["--test", "--bin", "--example", "--bench"];
    !args.iter().take_while(|a| *a != "--").any(|a| named.contains(&a.split('=').next().unwrap_or("")))
}

/// What decides the units cargo compiles, from a build's arguments: the verb (`test` and `build --tests` compile the
/// same units: « tests »), the packages (sorted), features, profile and target. Never the output flags (`-q`) nor a
/// test filter. Two builds with the same key and no newer source must rebuild nothing.
pub fn build_key(args: &[String]) -> String {
    let mut verb = args.first().map_or("", String::as_str).to_string();
    let (mut packages, mut rest) = (Vec::new(), Vec::new());
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        let value = args.get(i + 1).cloned().unwrap_or_default();
        match a {
            "--" => break,
            "-p" | "--package" => {
                packages.push(value);
                i += 1;
            }
            "--features" | "-F" | "--profile" | "--target" => {
                rest.push(format!("{a} {value}"));
                i += 1;
            }
            "--tests" if verb == "build" => verb = "test".into(),
            "--release" | "--workspace" | "--all" | "--all-features" | "--no-default-features" | "--lib" | "--bins" | "--all-targets" | "--tests" => rest.push(a.to_string()),
            _ => {}
        }
        i += 1;
    }
    if verb == "test" {
        verb = "tests".into();
    }
    packages.sort();
    packages.dedup();
    rest.sort();
    let p = packages.iter().map(|x| format!("-p {x}")).collect::<Vec<_>>();
    [vec![verb], p, rest].concat().join(" ")
}

/// TRUE when a green build with these arguments leaves EVERY release binary of the project up to date: only then may
/// `--install` trust it for a source younger than the binary (`stale_install`). A closed list of arguments: anything that
/// chooses a part (`-p`, `--bin`, `--target`, features) or is unknown here answers no, and the file times decide alone.
/// `manifest` = the root Cargo.toml: with a root package or `default-members`, cargo builds a part unless `--workspace`.
pub fn builds_every_release_binary(args: &[String], manifest: &str) -> bool {
    let has = |names: &[&str]| args.iter().any(|a| names.contains(&a.as_str()));
    let partial = manifest.lines().map(str::trim_start).any(|l| l.starts_with("[package]") || l.starts_with("default-members"));
    args.first().is_some_and(|v| v == "build")
        && args[1..].iter().all(|a| ["--release", "-r", "-q", "--quiet", "--workspace", "--all", "--locked", "--offline"].contains(&a.as_str()))
        && has(&["--release", "-r"])
        && (!partial || has(&["--workspace", "--all"]))
}

/// A build that rebuilt units although no source is newer than at the last build's start (operator 2026-12-20:
/// « prove we lose no time, and that it never comes back »). `prev` = the last build's key and newest source time.
/// Same key: something outside the sources changed (environment, toolchain, flags): an alarm. Another key: the
/// arguments moved (a different `-p` set unifies features differently and recompiles): said with both.
pub fn rebuild_without_change(prev: Option<(&str, u128)>, key: &str, newest: u128, rebuilt: usize) -> Option<String> {
    let (was, at) = prev?;
    if rebuilt == 0 || newest > at {
        return None;
    }
    Some(if was == key {
        format!("REBUILT WITHOUT A CHANGE: {rebuilt} unit(s) with no newer source and the same arguments (`{key}`): something outside the sources changed (environment, toolchain, flags)")
    } else {
        format!("rebuilt without a source change: {rebuilt} unit(s) because the arguments moved from `{was}` to `{key}` (build and test with the same -p set, features and profile)")
    })
}

#[cfg(test)]
mod waste_tests {
    use super::*;

    fn a(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn a_build_key_keeps_what_decides_the_units_and_nothing_else() {
        assert_eq!(build_key(&a("build --tests -q -p b -p a")), build_key(&a("test -p a -p b one_test")), "same units: a test run after its build");
        assert_eq!(build_key(&a("test -q -p a -- --nocapture")), "tests -p a");
        assert_ne!(build_key(&a("build -p a")), build_key(&a("build --tests -p a")));
        assert_ne!(build_key(&a("build -p a")), build_key(&a("build -p a --release")));
        assert_ne!(build_key(&a("test -p a")), build_key(&a("test -p a -p b")), "another package set unifies features otherwise");
        assert_eq!(build_key(&a("build --features x -p a")), "build -p a --features x");
    }

    #[test]
    fn a_build_of_named_targets_never_speaks_for_the_others() {
        for no in ["test -p a --test door", "build --bin x", "test --test=door", "build --example e -q", "build --bench b"] {
            assert!(!speaks_for_its_key(&a(no)), "{no}");
        }
        for yes in ["build --tests -p a", "test -p a one_test", "test -p a --bins --lib", "test -p a -- --test"] {
            assert!(speaks_for_its_key(&a(yes)), "{yes}");
        }
    }

    #[test]
    fn only_a_whole_release_build_vouches_for_every_binary() {
        let whole = "[workspace]\nmembers = [\"crates/*\"]\n";
        for yes in ["build --release", "build --release -q", "build -r --workspace --locked"] {
            assert!(builds_every_release_binary(&a(yes), whole), "{yes}");
        }
        for no in ["", "build", "build -q", "test --release", "build --release -p x", "build --release --bin x", "build --release --target t", "build --release --features f"] {
            assert!(!builds_every_release_binary(&a(no), whole), "{no}");
        }
        for part in ["[package]\nname = \"x\"\n[workspace]\n", "[workspace]\ndefault-members = [\"a\"]\n"] {
            assert!(!builds_every_release_binary(&a("build --release"), part), "{part}");
            assert!(builds_every_release_binary(&a("build --release --workspace"), part), "{part}");
        }
    }

    #[test]
    fn a_runners_rebuild_is_only_what_it_says() {
        let here = vec![("debug".to_string(), 2, 9), ("release".to_string(), 0, 4)];
        assert_eq!(rebuilt_count(&here, None, false), Some(2));
        assert_eq!(rebuilt_count(&here, None, true), None, "this machine's directory says nothing of a runner's build");
        assert_eq!(rebuilt_count(&here, Some(0), true), Some(0));
        assert_eq!(rebuilt_count(&[], None, false), None, "no cargo record: unknown, never nothing");
        assert_eq!(rebuilt_line(&here, Some(2), false), "rebuilt: debug 2 of 9 units");
        assert_eq!(rebuilt_line(&[("debug".into(), 0, 9)], Some(0), false), "rebuilt: nothing (9 units up to date)");
        assert_eq!(rebuilt_line(&[], Some(0), true), "rebuilt: nothing (said by the runner)");
        assert_eq!(rebuilt_line(&here, Some(5), true), "rebuilt: 5 units (said by the runner)");
        assert!(rebuilt_line(&[], None, false).starts_with("rebuilt: unknown"));
    }

    #[test]
    fn nothing_to_rebuild_needs_the_same_key_no_newer_source_and_the_artifacts() {
        let last = Some(("tests -p a", 5));
        assert!(nothing_to_rebuild(last, "tests -p a", Some(5), true));
        assert!(nothing_to_rebuild(last, "tests -p a", Some(4), true));
        assert!(!nothing_to_rebuild(last, "tests -p a", Some(6), true), "a newer source");
        assert!(!nothing_to_rebuild(last, "tests -p b", Some(5), true), "other arguments");
        assert!(!nothing_to_rebuild(last, "tests -p a", Some(5), false), "its directory was emptied");
        assert!(!nothing_to_rebuild(last, "tests -p a", None, true), "no source read: unknown");
        assert!(!nothing_to_rebuild(None, "tests -p a", Some(5), true), "never built");
    }

    #[test]
    fn artifacts_are_missing_from_an_empty_directory_with_no_park_or_a_runner_whose_zone_was_given_back() {
        for (leased, empty, parked) in (0..8).map(|i| (i & 1 != 0, i & 2 != 0, i & 4 != 0)) {
            assert_eq!(artifacts_present(false, leased, empty, parked), (empty, parked) != (true, false), "{leased} {empty} {parked}");
            assert_eq!(artifacts_present(true, leased, empty, parked), leased, "a runner: {leased} {empty} {parked}");
        }
    }

    #[test]
    fn a_needed_door_job_is_held_only_under_its_exact_name_and_every_one_counts() {
        let names = |l: &[&str]| l.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(all_held(&[], Some(&[])), "a project that needs nothing misses nothing");
        assert!(all_held(&names(&["zone"]), Some(&names(&["other", "zone"]))));
        assert!(!all_held(&names(&["zone"]), Some(&names(&["zone 2"]))), "never a part of a name");
        assert!(!all_held(&names(&["zone", "disk"]), Some(&names(&["zone"]))), "every one of them");
        assert!(all_held(&names(&["zone"]), None), "an unreadable door never costs a whole compilation's memory");
    }

    #[test]
    fn a_rebuild_with_no_newer_source_is_said_with_its_cause() {
        assert_eq!(rebuild_without_change(None, "tests -p a", 5, 3), None, "no last build: nothing to compare");
        assert_eq!(rebuild_without_change(Some(("tests -p a", 5)), "tests -p a", 5, 0), None, "nothing rebuilt");
        assert_eq!(rebuild_without_change(Some(("tests -p a", 5)), "tests -p a", 6, 3), None, "a newer source: rebuilding is due");
        assert!(rebuild_without_change(Some(("tests -p a", 5)), "tests -p a", 5, 3).unwrap().starts_with("REBUILT WITHOUT A CHANGE: 3 unit(s)"));
        let moved = rebuild_without_change(Some(("tests -p a -p b", 5)), "tests -p a", 5, 2).unwrap();
        assert!(moved.contains("`tests -p a -p b` to `tests -p a`"), "{moved}");
    }
}
