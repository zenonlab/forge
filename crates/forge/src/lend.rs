//! The cores lent to THIS build while it runs: read again at each change of the door's ledger and each watch turn.
use super::*;

pub(crate) struct Lending {
    /// `None`: nothing can be lent (a runner on another system, or no jobserver here), cargo keeps its fixed jobs.
    tokens: Option<forge_os::Tokens>,
    granted: u32,
    /// The most jobs this build was ever allowed at once: what its measures are divided by.
    most: u32,
}

impl Lending {
    /// `far` = the build runs on another system (a WSL runner): this system's tokens mean nothing there.
    pub(crate) fn new(temp: &Path, far: bool) -> Lending {
        let tokens = if far { None } else { forge_os::Tokens::new(temp).map_err(|e| say(&format!("idle cores are not lent to this build: {e}"))).ok() };
        Lending { tokens, granted: 1, most: 1 }
    }

    pub(crate) fn env(&self) -> Option<(&'static str, String)> {
        self.tokens.as_ref().map(|t| (forge_os::JOBSERVER_VAR, t.auth().to_string()))
    }

    /// The build started with `granted` jobs: until then its cargo has one.
    pub(crate) fn started(&mut self, granted: u32) {
        self.granted = granted.max(1);
        self.most = self.granted;
        if let Some(t) = &self.tokens {
            t.set_jobs(self.granted);
        }
    }

    /// Reads the machine again and gives this build what is idle, or takes back what no longer is.
    pub(crate) fn judge(&mut self, beside: usize, need_of: &str, ceiling_mb: Option<u64>, tight: bool) {
        let Some(t) = &self.tokens else { return };
        let Some((usable, held)) = forge_os::cores_held() else { return };
        let jobs = forge_decide::jobs_with_loan(self.granted, usable, held, beside, forge_os::need_now(need_of), ceiling_mb, tight);
        t.set_jobs(jobs);
        if jobs > self.most {
            say(&format!("idle cores lent: up to {jobs} job(s), {} of its own", self.granted));
            self.most = jobs;
        }
    }

    pub(crate) fn most(&self) -> u32 {
        self.most
    }
}
