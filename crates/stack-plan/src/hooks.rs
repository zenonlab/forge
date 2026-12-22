//! The git hooks a project carries: the stack's line in each, and the execute bit git needs to run them.

/// Where forge and stack are published: a contributor without `stack` installs it from there.
pub const URL: &str = "https://github.com/zenonlab/forge";

/// The line the stack puts in a hook (one per hook). Fails closed: no `stack` on PATH = refused, said.
pub fn hook_line(hook: &str) -> String {
    let arg = if hook == "commit-msg" { " \"$1\"" } else { "" };
    format!("stack hook {hook}{arg} || {{ echo \"{hook} REFUSED by the stack (read above; no stack on PATH? cargo install --git {URL} stack)\" >&2; exit 1; }}", URL = URL)
}

fn is_stack_line(l: &str, hook: &str) -> bool {
    l.trim_start().starts_with(&format!("stack hook {hook}"))
}

/// The hook file with the stack's line: `None` = already there (nothing to write). A hook that exists keeps
/// every line it has; the stack's line goes at the end, before a final `exit 0` if the hook ends with one.
pub fn hook_with_line(existing: Option<&str>, hook: &str) -> Option<String> {
    let line = hook_line(hook);
    match existing {
        None => Some(format!("#!/bin/sh\n# The project stack ({}, `stack check`): personal-data gates and English where declared.\n{line}\n", URL)),
        Some(t) if t.lines().any(|l| l.trim() == line) => None,
        // ⚠️ An OLDER stack line (same `stack hook <hook>` start, other text) is REPLACED in place, never
        // doubled: two lines would run the gates twice and the stale one would keep a dead install hint.
        Some(t) if t.lines().any(|l| is_stack_line(l, hook)) => {
            let lines: Vec<String> = t.lines().map(|l| if is_stack_line(l, hook) { line.clone() } else { l.to_string() }).collect();
            Some(lines.join("\n") + "\n")
        }
        Some(t) => {
            let mut lines: Vec<&str> = t.lines().collect();
            let at = match lines.iter().rposition(|l| !l.trim().is_empty()) {
                Some(i) if lines[i].trim() == "exit 0" => i,
                _ => lines.len(),
            };
            lines.insert(at, &line);
            Some(lines.join("\n") + "\n")
        }
    }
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
        let new = hook_with_line(Some(old), "pre-commit").unwrap();
        assert_eq!(new.matches("stack hook pre-commit").count(), 1, "{new}");
        assert!(new.contains(&hook_line("pre-commit")) && new.contains("node check.js") && new.ends_with("exit 0\n"), "{new}");
        assert_eq!(hook_with_line(Some(&new), "pre-commit"), None);
        assert!(hook_line("pre-commit").contains("cargo install --git https://github.com/zenonlab/forge stack"));
    }

    #[test]
    fn a_hook_keeps_its_lines_and_gets_the_stack_line_once() {
        let fresh = hook_with_line(None, "pre-commit").unwrap();
        assert!(fresh.starts_with("#!/bin/sh\n") && fresh.contains("stack hook pre-commit ||"));
        assert_eq!(hook_with_line(Some(&fresh), "pre-commit"), None, "idempotent");
        let mine = "#!/bin/sh\nset -eu\nnode check.js\nexit 0\n";
        let merged = hook_with_line(Some(mine), "commit-msg").unwrap();
        let lines: Vec<&str> = merged.lines().collect();
        assert_eq!((lines[2], lines[4]), ("node check.js", "exit 0"), "{merged}");
        assert!(lines[3].starts_with("stack hook commit-msg \"$1\" ||"));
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
