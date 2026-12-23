//! The git hooks a project carries: the stack's line in each, and the execute bit git needs to run them.

/// Where forge and stack are published: a contributor without `stack` installs it from there.
pub const URL: &str = "https://github.com/zenonlab/forge";

/// May the files of this repository name where the stack is published? A private one, and one published through
/// `stack publish` (its own publish address is set), may. A public repository pushed straight from its owner's
/// account may NOT: the address would tie that account to the publisher's, for good (2026-12-23, caught before a commit).
pub fn names_the_publisher(public: bool, publish_url: Option<&str>) -> bool {
    !public || publish_url.is_some()
}

/// The line the stack puts in a hook (one per hook). `named` (`names_the_publisher`): fails closed, no `stack` on
/// PATH = refused, with where to get it. Not named: a contributor without `stack` commits (the shell says it is
/// missing), with it the line fails closed all the same.
pub fn hook_line(hook: &str, named: bool) -> String {
    let arg = if hook == "commit-msg" { " \"$1\"" } else { "" };
    if !named {
        return format!("stack hook {hook}{arg} || ! command -v stack >/dev/null || {{ echo \"{hook} REFUSED by the stack (read above)\" >&2; exit 1; }}");
    }
    format!("stack hook {hook}{arg} || {{ echo \"{hook} REFUSED by the stack (read above; no stack on PATH? cargo install --git {URL} stack)\" >&2; exit 1; }}", URL = URL)
}

fn is_stack_line(l: &str, hook: &str) -> bool {
    l.trim_start().starts_with(&format!("stack hook {hook}"))
}

/// Is the stack's line below an `exec`, where the shell never goes?
fn never_runs(text: &str, hook: &str) -> bool {
    text.lines().skip_while(|l| !l.starts_with("exec ")).any(|l| is_stack_line(l, hook))
}

/// The hook file with the stack's line: `None` = already there (nothing to write). A hook that exists keeps
/// every line it has; the stack's line goes at the end, before a final `exit 0` if the hook ends with one.
pub fn hook_with_line(existing: Option<&str>, hook: &str, named: bool) -> Option<String> {
    let line = hook_line(hook, named);
    let from = if named { format!("{URL}, ") } else { String::new() };
    match existing {
        None => Some(format!("#!/bin/sh\n# The project stack ({from}`stack check`): personal-data gates and English where declared.\n{line}\n")),
        // ⚠️ A line that starts with `exec` at the left margin replaces the shell: nothing after it ever runs
        // (mcp-switchboard, 2026-12-12: "installed", never played). The stack's line goes above it.
        Some(t) if never_runs(t, hook) => {
            let kept: Vec<&str> = t.lines().filter(|l| !is_stack_line(l, hook)).collect();
            hook_with_line(Some(&(kept.join("\n") + "\n")), hook, named)
        }
        Some(t) if t.lines().any(|l| l.trim() == line) => None,
        // ⚠️ An OLDER stack line (same `stack hook <hook>` start, other text) is REPLACED in place, never
        // doubled: two lines would run the gates twice and the stale one would keep a dead install hint.
        Some(t) if t.lines().any(|l| is_stack_line(l, hook)) => {
            let lines: Vec<String> = t.lines().map(|l| if is_stack_line(l, hook) { line.clone() } else { l.to_string() }).collect();
            Some(lines.join("\n") + "\n")
        }
        Some(t) => {
            let mut lines: Vec<&str> = t.lines().collect();
            let last = lines.iter().rposition(|l| !l.trim().is_empty()).filter(|&i| lines[i].trim() == "exit 0");
            let at = lines.iter().position(|l| l.starts_with("exec ")).or(last).unwrap_or(lines.len());
            lines.insert(at, &line);
            Some(lines.join("\n") + "\n")
        }
    }
}

/// Does this hook lack the stack's line? Either form counts: `stack install` picks the one the repository may carry.
pub fn lacks_hook_line(existing: Option<&str>, hook: &str) -> bool {
    [true, false].iter().all(|&named| hook_with_line(existing, hook, named).is_some())
}

/// The hooks git records WITHOUT their execute bit, from `git ls-files -s <hooks folder>` (`<mode> <sha> <stage>\t<path>`).
/// ⚠️ Read in git's records, NEVER on the disk: Windows shows every file executable, while git on Linux and macOS
/// IGNORES a hook without the bit, so the checks before a commit vanish there without a word (2026-12-22).
/// A file with an extension beside the hooks (a README, a script a hook starts with `sh`) is not a hook.
pub fn hooks_not_executable(ls_files: &str) -> Vec<String> {
    ls_files
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(record, path)| !record.starts_with("100755 ") && !path.rsplit('/').next().unwrap_or(path).contains('.'))
        .map(|(_, path)| path.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_stack_line_is_replaced_in_place_never_doubled() {
        let old = "#!/bin/sh\nnode check.js\nstack hook pre-commit || { echo old >&2; exit 1; }\nexit 0\n";
        let new = hook_with_line(Some(old), "pre-commit", true).unwrap();
        assert_eq!(new.matches("stack hook pre-commit").count(), 1, "{new}");
        assert!(new.contains(&hook_line("pre-commit", true)) && new.contains("node check.js") && new.ends_with("exit 0\n"), "{new}");
        assert_eq!(hook_with_line(Some(&new), "pre-commit", true), None);
        assert!(hook_line("pre-commit", true).contains("cargo install --git https://github.com/zenonlab/forge stack"));
    }

    #[test]
    fn a_hook_keeps_its_lines_and_gets_the_stack_line_once() {
        let fresh = hook_with_line(None, "pre-commit", true).unwrap();
        assert!(fresh.starts_with("#!/bin/sh\n") && fresh.contains("stack hook pre-commit ||"));
        assert_eq!(hook_with_line(Some(&fresh), "pre-commit", true), None, "idempotent");
        let mine = "#!/bin/sh\nset -eu\nnode check.js\nexit 0\n";
        let merged = hook_with_line(Some(mine), "commit-msg", true).unwrap();
        let lines: Vec<&str> = merged.lines().collect();
        assert_eq!((lines[2], lines[4]), ("node check.js", "exit 0"), "{merged}");
        assert!(lines[3].starts_with("stack hook commit-msg \"$1\" ||"));
    }

    #[test]
    fn the_stack_line_never_sits_below_an_exec() {
        let own = "#!/bin/sh\n# judge\nexec node judge.mjs\n";
        let new = hook_with_line(Some(own), "pre-commit", true).unwrap();
        assert!(new.find("stack hook").unwrap() < new.find("exec node").unwrap(), "{new}");
        assert_eq!(hook_with_line(Some(&new), "pre-commit", true), None);
        // One placed below by an older stack is missing, and moves up.
        let dead = format!("{own}{}\n", hook_line("pre-commit", true));
        assert!(lacks_hook_line(Some(&dead), "pre-commit"));
        assert_eq!(hook_with_line(Some(&dead), "pre-commit", true).as_deref(), Some(new.as_str()));
    }

    #[test]
    fn a_public_repository_pushed_by_its_owner_never_names_the_publisher() {
        assert!(names_the_publisher(false, None) && names_the_publisher(true, Some("https://example.test/x")));
        assert!(!names_the_publisher(true, None));
        for hook in ["pre-commit", "commit-msg"] {
            let fresh = hook_with_line(None, hook, false).unwrap();
            assert!(!fresh.contains("://") && fresh.contains(&format!("stack hook {hook}")), "{fresh}");
            assert_eq!(hook_with_line(Some(&fresh), hook, false), None);
            assert!(!lacks_hook_line(Some(&fresh), hook) && lacks_hook_line(Some("#!/bin/sh\n"), hook) && lacks_hook_line(None, hook));
            // A line that named it is replaced, in place.
            let was = hook_with_line(Some("#!/bin/sh\nnode check.js\n"), hook, true).unwrap();
            let now = hook_with_line(Some(&was), hook, false).unwrap();
            assert!(!lacks_hook_line(Some(&was), hook));
            assert!(was.contains(URL) && !now.contains("://") && now.matches("stack hook").count() == 1, "{now}");
        }
        assert!(!crate::initial_conf(true, &[], &crate::Build::Forge, false).contains("://"));
        assert!(crate::initial_conf(true, &[], &crate::Build::Forge, true).contains(URL));
    }

    /// F22: a hook recorded 100644 is named, one recorded 100755 is not, and a file beside the hooks never is.
    #[test]
    fn a_hook_without_its_execute_bit_is_named() {
        let records = "100644 aaaa 0\t.githooks/commit-msg\n100755 bbbb 0\t.githooks/pre-commit\n100644 cccc 0\t.githooks/README.md\n";
        assert_eq!(hooks_not_executable(records), vec![".githooks/commit-msg".to_string()]);
        assert!(hooks_not_executable("").is_empty());
        assert_eq!(hooks_not_executable("100644 aaaa 0\tpre-push\n"), vec!["pre-push".to_string()], "hooks at the root");
        assert!(hooks_not_executable("100644 aaaa 0\tgit.hooks/notes.txt\n").is_empty());
        assert_eq!(hooks_not_executable("100644 aaaa 0\tgit.hooks/pre-push\n"), vec!["git.hooks/pre-push".to_string()], "a dot in the folder");
    }
}
