//! What stops a publication (`stack publish`), and the form of its identity: pure decisions, the calls live in `stack`.

/// CI of the public main (DESIGN: a red CI is read before the next publication, never discovered days later).
/// `runs` = the JSON of `gh run list --json conclusion,status,displayTitle -L 1` for main. A finished run that
/// failed blocks the publication unless the message says it fixes it (a `Fixes-CI:` line naming the red);
/// a running or green run, or no run yet, never blocks.
pub fn ci_refusal(runs: &str, message: &str) -> Option<String> {
    let field = |k: &str| runs.split(&format!("\"{k}\":\"")).nth(1).and_then(|r| r.split('"').next()).unwrap_or("");
    let red = ["failure", "timed_out", "startup_failure", "cancelled"].contains(&field("conclusion"));
    let declared = message.lines().any(|l| l.starts_with("Fixes-CI:") && l.len() > "Fixes-CI:".len() + 1);
    (red && !declared).then(|| {
        format!(
            "REFUSED: the public main's CI is red ({}: « {} »): fix it first, then publish with a `Fixes-CI: <the red>` line",
            field("conclusion"),
            field("displayTitle")
        )
    })
}

/// The `gh run view --json jobs` filter `never_taken` reads: one line `<conclusion> <steps played> <name>` per job that
/// did not end well.
pub const RED_JOBS: &str = r#".jobs[] | select(.conclusion != "success" and .conclusion != "skipped") | "\(.conclusion) \(.steps | length) \(.name)""#;

/// The id of the run `ci_refusal` judged.
pub fn run_id(runs: &str) -> Option<String> {
    let digits: String = runs.split("\"databaseId\":").nth(1)?.chars().take_while(char::is_ascii_digit).collect();
    Some(digits).filter(|d| !d.is_empty())
}

/// The jobs of a red run, when NONE of them ever ran: the CI had no machine to give (« not acquired by Runner »,
/// 2026-12-23: a Mac never attributed blocked three publications). They judged nothing, so they are not a red.
/// WARNING: one job that played one step, or that failed, keeps the whole run red; an unreadable list too.
pub fn never_taken(jobs: &str) -> Option<String> {
    let names: Option<Vec<&str>> = jobs.lines().filter(|l| !l.trim().is_empty()).map(|l| l.strip_prefix("cancelled 0 ")).collect();
    names.filter(|n| !n.is_empty()).map(|n| n.join(", "))
}

/// The non-empty lines of what a program listed.
pub fn named_lines(said: &str) -> Vec<String> {
    said.lines().filter(|l| !l.trim().is_empty()).map(String::from).collect()
}

/// The push token the variable `var` holds; unset or empty is refused by the variable's name, never by git an hour later.
pub fn token(var: &str, value: Option<String>) -> Result<String, String> {
    value.filter(|t| !t.is_empty()).ok_or_else(|| format!("REFUSED: {var} is unset"))
}

/// The `mutate-paths` patterns of an `assay.conf` (git pathspecs): empty = the project mutates nothing.
pub fn mutate_paths(assay_conf: &str) -> Vec<String> {
    assay_conf.lines().filter_map(|l| l.trim().strip_prefix("mutate-paths ")).flat_map(|v| v.split_whitespace().map(String::from)).collect()
}

/// Why a publication is refused for its mutation proof, or `None`. Since 2026-12-19 a commit never waits for its
/// mutation (it runs in the background): the PUBLICATION is where an unproven tree stops. `proof` = the text of
/// `.git/assay/mutation-proof` (line 1 its tree; `blind`/`unbuilt` lines = hunks no test saw), `None` = absent;
/// `changed` = the mutated files that differ between that tree and HEAD, `None` = not measurable (refused, never
/// guessed). 🛑 Never let a missing proof, a blind hunk or code changed since the proof publish.
pub fn mutation_refusal(proof: Option<&str>, changed: Option<&[String]>) -> Option<String> {
    let how = "start `assay start --mutate auto`, read `assay status` once it is done, then publish again";
    let Some(text) = proof.filter(|t| !t.lines().next().unwrap_or("").trim().is_empty()) else {
        return Some(format!("REFUSED: no mutation proof in this repository: {how}"));
    };
    let unproven: Vec<&str> = text.lines().filter(|l| l.starts_with("blind ") || l.starts_with("unbuilt ")).collect();
    if !unproven.is_empty() {
        return Some(format!("REFUSED: the last mutation saw hunks no test catches ({}): write their tests, then {how}", unproven.join("; ")));
    }
    match changed {
        None => Some(format!("REFUSED: cannot compare the proven tree with HEAD: {how}")),
        Some(c) if !c.is_empty() => Some(format!("REFUSED: code changed since the last mutation proof ({}): {how}", c.join(", "))),
        Some(_) => None,
    }
}

/// Why a publication is refused for its TESTS, or `None` (F26). Paid 2026-12-21 (twice) and 2026-12-23: a test known red
/// here was published, the public CI said it an hour later. `code` and `said` = what `assay proven` answered about HEAD
/// (`None` = killed). 🛑 Only 0 publishes: an answer that could not judge is refused, never read as green.
pub fn proof_refusal(code: Option<i32>, said: &str) -> Option<String> {
    if code == Some(0) {
        return None;
    }
    let named: Vec<&str> = said.lines().filter(|l| l.starts_with("NOT PROVEN ") || l.starts_with("REFUSED")).collect();
    let what = if named.is_empty() { said.lines().last().unwrap_or("no answer").to_string() } else { named.join("; ") };
    Some(format!("REFUSED: a test has no green on the committed code ({what}): `assay start`, then `assay wait`, then publish again"))
}

/// Lines (1-based) of a public commit message naming a co-author or a session (`Co-Authored-By:`,
/// `<word>-Session:`, any case): a public commit carries the publishing identity only.
pub fn private_trailers(message: &str) -> Vec<usize> {
    message
        .lines()
        .enumerate()
        .filter(|(_, l)| {
            let l = l.to_ascii_lowercase();
            l.starts_with("co-authored-by:") || l.split_once(':').is_some_and(|(k, _)| k.ends_with("-session") && k.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        })
        .map(|(i, _)| i + 1)
        .collect()
}

/// The HTTP header git sends to push with a token (GitHub's `x-access-token` basic form).
/// ⚠️ It travels through `GIT_CONFIG_*` variables, NEVER a `-c` argument: an argument is readable by every
/// process of the machine (process list), the environment of a child is not.
pub fn basic_auth(token: &str) -> String {
    format!("Authorization: Basic {}", base64(format!("x-access-token:{token}").as_bytes()))
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-19: the commit no longer waits for its mutation; the publication refuses what it did not prove.
    #[test]
    fn a_publication_needs_a_mutation_proof_of_exactly_its_code() {
        assert_eq!(mutate_paths("name x\nmutate-paths crates/*/src/*.rs\n"), vec!["crates/*/src/*.rs".to_string()]);
        assert!(mutate_paths("name x\n").is_empty());
        let none: &[String] = &[];
        let ok = "t1\nred crates/a/src/lib.rs:3 == => !=\n";
        assert_eq!(mutation_refusal(Some(ok), Some(none)), None, "proven on exactly this code");
        assert!(mutation_refusal(None, Some(none)).unwrap().contains("no mutation proof"));
        assert!(mutation_refusal(Some("\nred x\n"), Some(none)).is_some(), "a proof without its tree proves nothing");
        let blind = mutation_refusal(Some("t1\nred a\nblind crates/a/src/lib.rs:9 x\n"), Some(none)).unwrap();
        assert!(blind.contains("blind crates/a/src/lib.rs:9"), "{blind}");
        assert!(mutation_refusal(Some("t1\nunbuilt crates/a/src/lib.rs:9 x\n"), Some(none)).is_some());
        let moved = mutation_refusal(Some(ok), Some(&["crates/a/src/lib.rs".to_string()])).unwrap();
        assert!(moved.contains("changed since") && moved.contains("crates/a/src/lib.rs"), "{moved}");
        assert!(mutation_refusal(Some(ok), None).unwrap().contains("cannot compare"));
    }

    /// Sabotages: a red answer let through, an answer that cannot judge read as green.
    #[test]
    fn a_publication_needs_every_test_green_on_the_committed_code() {
        assert_eq!(proof_refusal(Some(0), "PROVEN: every test is green on the committed code"), None);
        let red = proof_refusal(Some(1), "selection (marks test): 1 of 2 tests\nNOT PROVEN test: a\nNOT PROVEN models: M\n").unwrap();
        assert!(red.contains("NOT PROVEN test: a; NOT PROVEN models: M") && !red.contains("selection"), "{red}");
        assert!(proof_refusal(Some(2), "usage: assay run\n").unwrap().contains("usage"), "an assay without the command proves nothing");
        assert!(proof_refusal(None, "").unwrap().contains("no answer"));
    }

    #[test]
    fn base64_matches_the_standard_vectors_and_the_header_form() {
        assert_eq!([base64(b"M"), base64(b"Ma"), base64(b"Man"), base64(b"")], ["TQ==", "TWE=", "TWFu", ""]);
        assert_eq!(basic_auth("t"), "Authorization: Basic eC1hY2Nlc3MtdG9rZW46dA==");
    }

    #[test]
    fn co_author_and_session_lines_are_found_any_case_and_nothing_else() {
        let m = "Add a door\n\nCo-Authored-By: someone <a@b.c>\nmeasured: x\nclaude-SESSION: https://x\nRe-session note: fine";
        assert_eq!(private_trailers(m), vec![3, 5]);
        assert!(private_trailers("Add a door\n\nThe session: kept\n").is_empty());
    }

    #[test]
    fn a_token_is_refused_by_its_variable_and_a_list_has_no_empty_name() {
        assert_eq!(token("A_PAT", Some("t".into())), Ok("t".into()));
        assert_eq!(token("A_PAT", Some(String::new())), Err("REFUSED: A_PAT is unset".into()));
        assert!(token("A_PAT", None).is_err());
        assert_eq!(named_lines("a\n\n b\n"), ["a", " b"]);
        assert!(named_lines("").is_empty());
    }

    /// Sabotages: a job that played read as never taken, an unreadable list read as « nothing ran ».
    #[test]
    fn a_ci_job_no_machine_took_is_not_a_red_and_one_that_played_is() {
        assert_eq!(never_taken("cancelled 0 test (macos-latest)\n").as_deref(), Some("test (macos-latest)"));
        assert_eq!(never_taken("cancelled 0 a\ncancelled 7 b\n"), None, "b was cut while it played");
        assert_eq!(never_taken("cancelled 0 a\nfailure 0 b\n"), None);
        assert_eq!(never_taken("\n"), None);
        assert_eq!(run_id(r#"[{"conclusion":"failure","databaseId":51383474104,"status":"completed"}]"#).as_deref(), Some("51383474104"));
        assert_eq!(run_id("[]"), None);
    }

    #[test]
    fn a_red_public_ci_blocks_the_next_publication_until_a_message_fixes_it() {
        let red = r#"[{"conclusion":"failure","displayTitle":"Cores through the door","status":"completed"}]"#;
        let r = ci_refusal(red, "Title\n\nBody\n").expect("a red CI blocks");
        assert!(r.contains("failure") && r.contains("Cores through the door") && r.contains("Fixes-CI:"), "{r}");
        assert_eq!(ci_refusal(red, "Title\n\nFixes-CI: door case 8 on Linux\n"), None);
        assert!(ci_refusal(red, "Title\nFixes-CI:\n").is_some(), "an empty Fixes-CI names nothing");
        assert_eq!(ci_refusal(r#"[{"conclusion":"success","displayTitle":"x","status":"completed"}]"#, "T"), None);
        assert_eq!(ci_refusal(r#"[{"conclusion":"","displayTitle":"x","status":"in_progress"}]"#, "T"), None);
        assert_eq!(ci_refusal("[]", "T"), None);
        assert!(ci_refusal(r#"[{"conclusion":"timed_out","displayTitle":"x","status":"completed"}]"#, "T").is_some());
    }
}
