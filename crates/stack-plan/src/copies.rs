//! Which projects are owed a second copy (`stack copies`, F35). Pure.

/// `found` = every repository's name and the number of its commits no remote holds, as git printed it (`None` = git did
/// not answer). Returns the places in `found` of those to copy, and the reds: a repository git cannot read, and one
/// whose name another already took (one folder per name in the place: the second would overwrite the first).
pub fn copies_owed(found: &[(&str, Option<&str>)]) -> (Vec<usize>, Vec<String>) {
    let (mut owed, mut reds) = (Vec::new(), Vec::new());
    let mut taken = std::collections::HashSet::new();
    for (i, (name, alone)) in found.iter().enumerate() {
        match alone.and_then(|n| n.trim().parse::<u64>().ok()) {
            None => reds.push(format!("{name}: git does not say which commits exist here only")),
            Some(0) => {}
            Some(_) if !taken.insert(name.to_lowercase()) => reds.push(format!("{name}: not copied, another repository has the same name")),
            Some(_) => owed.push(i),
        }
    }
    (owed, reds)
}

/// The branches of a project (`for-each-ref`, one line per branch: its commit and its name) that its copy does not hold at
/// the same commit. git refuses some of them without an error (a project cloned with a part of its history: exit 0).
pub fn branches_not_copied(project: &str, copy: &str) -> Vec<String> {
    let held: std::collections::HashSet<&str> = copy.lines().map(str::trim).collect();
    project.lines().map(str::trim).filter(|l| !l.is_empty() && !held.contains(l)).map(|l| l.split_once(' ').map_or(l, |(_, name)| name).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_the_copy_lacks_or_holds_elsewhere_is_named() {
        let project = "aa refs/heads/main\nbb refs/heads/new\ncc refs/heads/moved\n";
        assert_eq!(branches_not_copied(project, "c0 refs/heads/moved\naa refs/heads/main\ndd refs/heads/old\n"), ["refs/heads/new", "refs/heads/moved"]);
        assert!(branches_not_copied(project, project).is_empty());
    }

    #[test]
    fn only_what_no_remote_holds_is_owed_and_nothing_unread_or_overwritten_is_silent() {
        let (owed, reds) = copies_owed(&[("pushed", Some("0")), ("shop", Some("3\n")), ("deaf", None), ("odd", Some("x")), ("Shop", Some("1")), ("tool", Some("1"))]);
        assert_eq!(owed, [1, 5]);
        assert_eq!(reds.len(), 3, "{reds:?}");
        assert!(reds[0].starts_with("deaf: git does not say") && reds[1].starts_with("odd: git") && reds[2].starts_with("Shop: not copied"), "{reds:?}");
    }
}
