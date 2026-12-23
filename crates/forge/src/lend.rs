//! The cores lent to THIS build while it runs: read again at each change of the door's ledger and each watch turn.
use super::*;

/// Who holds the build's tokens.
enum Tokens {
    Here(forge_os::Tokens),
    /// The runner, on another system: until the build started, nobody.
    There(Option<forge_os::FarTokens>),
    /// Nothing can be lent (no jobserver here, or a runner that cannot hold one): cargo keeps its fixed jobs.
    No,
}

pub(crate) struct Lending {
    tokens: Tokens,
    granted: u32,
    /// The most jobs this build was ever allowed at once: what its measures are divided by.
    most: u32,
}

impl Lending {
    /// `at`: who holds them (`forge_decide::runner_and_tokens`).
    pub(crate) fn new(temp: &Path, at: forge_decide::TokensAt) -> Lending {
        let tokens = match at {
            forge_decide::TokensAt::Runner => Tokens::There(None),
            forge_decide::TokensAt::Nobody => Tokens::No,
            forge_decide::TokensAt::Here => match forge_os::Tokens::new(temp) {
                Ok(t) => Tokens::Here(t),
                Err(e) => {
                    say(&format!("idle cores are not lent to this build: {e}"));
                    Tokens::No
                }
            },
        };
        Lending { tokens, granted: 1, most: 1 }
    }

    pub(crate) fn env(&self) -> Option<(&'static str, String)> {
        match &self.tokens {
            Tokens::Here(t) => Some((forge_os::JOBSERVER_VAR, t.auth().to_string())),
            _ => None,
        }
    }

    /// The build started with `granted` jobs: until then its cargo has one. `input` = its standard input, the way to a
    /// runner that holds the tokens.
    pub(crate) fn started(&mut self, granted: u32, input: Option<std::process::ChildStdin>) {
        self.granted = granted.max(1);
        self.most = self.granted;
        if let Tokens::There(t) = &mut self.tokens {
            *t = input.and_then(forge_os::FarTokens::new);
        }
        self.set_jobs(self.granted);
    }

    /// `false`: nobody holds tokens for this build.
    fn set_jobs(&mut self, jobs: u32) -> bool {
        match &mut self.tokens {
            Tokens::Here(t) => t.set_jobs(jobs),
            Tokens::There(Some(t)) => t.set_jobs(jobs),
            Tokens::There(None) | Tokens::No => return false,
        }
        true
    }

    /// Reads the machine again and gives this build what is idle, or takes back what no longer is.
    pub(crate) fn judge(&mut self, beside: usize, need_of: &str, ceiling_mb: Option<u64>, tight: bool) {
        let Some((usable, held)) = forge_os::cores_held() else { return };
        let jobs = forge_decide::jobs_with_loan(self.granted, usable, held, beside, forge_os::need_now(need_of), ceiling_mb, tight);
        let handed = self.set_jobs(jobs);
        if forge_decide::new_loan(handed, jobs, self.most) {
            say(&format!("idle cores lent: up to {jobs} job(s), {} of its own", self.granted));
            self.most = jobs;
        }
    }

    pub(crate) fn most(&self) -> u32 {
        self.most
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build whose tokens nobody holds takes no loan: said nowhere, counted in no measure.
    #[test]
    fn a_build_whose_tokens_nobody_holds_takes_no_loan() {
        for tokens in [Tokens::No, Tokens::There(None)] {
            let mut l = Lending { tokens, granted: 2, most: 2 };
            assert!(!l.set_jobs(9));
            l.started(3, None);
            assert_eq!(l.most(), 3, "what the door gave, no more");
        }
    }
}
