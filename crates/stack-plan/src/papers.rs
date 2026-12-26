//! The papers a PUBLIC project shows whoever finds it: what it is, what they may do with it, whom to tell of a flaw (F34).

/// The page `stack install` writes. It names no address: git's own history carries the publisher's, always the current one.
pub const SECURITY: &str = "# Security\n\n\
Found a flaw? Please do not open a public issue with its details.\n\n\
- Write to the author of the last commit: `git log -1 --format=%ae`.\n\
- Say which version (`git rev-parse HEAD`), which system, and the shortest way to see it.\n\n\
Only the latest commit of `main` is maintained: a fix lands there, with a test that fails without it.\n\
Known flaws of the third-party libraries are looked for before every publication (`stack flaws`).\n";

/// The papers a project lacks, from its `stack.conf` and the names at its root; a private project owes none. The one line
/// that says « public » is read by itself: a conf refused for another reason still says whom it is shown to.
pub fn papers_missing(conf: &str, root_names: &[String]) -> Vec<&'static str> {
    let public = conf.lines().any(|l| l.split_once('#').map_or(l, |(said, _)| said).split_whitespace().eq(["visibility", "public"]));
    let has = |stem: &str| root_names.iter().any(|n| n.split_once('.').map_or(n.as_str(), |(s, _)| s).eq_ignore_ascii_case(stem));
    let owed: [(&[&str], &'static str); 3] = [
        (&["readme"], "README.md: what the project is"),
        (&["license", "licence", "copying"], "LICENSE: what others may do with it (its author chooses)"),
        (&["security"], "SECURITY.md: whom to tell of a flaw (stack install writes it)"),
    ];
    owed.iter().filter(|(stems, _)| public && !stems.iter().any(|s| has(s))).map(|(_, said)| *said).collect()
}

/// The page `stack install` writes: in a public project that has none, never over one its author wrote.
pub fn page_to_write(public: bool, there: bool) -> Option<&'static str> {
    (public && !there).then_some(SECURITY)
}

#[cfg(test)]
mod tests {
    use super::{page_to_write, papers_missing, SECURITY};

    #[test]
    fn the_page_is_written_only_in_a_public_project_that_has_none() {
        assert_eq!(page_to_write(true, false), Some(SECURITY));
        assert_eq!([page_to_write(true, true), page_to_write(false, false), page_to_write(false, true)], [None; 3]);
    }

    #[test]
    fn a_public_project_shows_its_three_papers_and_a_private_one_owes_none() {
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let public = "gates all\nvisibility  public # shown\n";
        assert_eq!(papers_missing(public, &names(&["README.md", "LICENSE", "SECURITY.md"])), Vec::<&str>::new());
        assert_eq!(papers_missing(public, &names(&["readme", "COPYING.txt", "Security.md"])), Vec::<&str>::new());
        for private in ["visibility private\n", "# visibility public\n", ""] {
            assert_eq!(papers_missing(private, &[]), Vec::<&str>::new(), "{private:?}");
        }
        for (gone, said) in [("README.md", "README.md:"), ("LICENSE", "LICENSE:"), ("SECURITY.md", "SECURITY.md:")] {
            let left: Vec<String> = names(&["README.md", "LICENSE", "SECURITY.md", "src"]).into_iter().filter(|n| n != gone).collect();
            let m = papers_missing(public, &left);
            assert!(m.len() == 1 && m[0].starts_with(said), "{gone}: {m:?}");
        }
    }
}
