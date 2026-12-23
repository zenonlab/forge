//! The tokens cargo asks for each job beyond its first (GNU make's jobserver, which cargo and rustc speak): forge holds
//! the reserve, so it can add jobs to a build that runs and take them back. A named semaphore on Windows, a fifo on Unix:
//! the two forms cargo opens from `CARGO_MAKEFLAGS`.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};

#[cfg(unix)]
use fifo::Reserve;
#[cfg(windows)]
use crate::win::Reserve;

/// The variable cargo reads first to find a jobserver.
pub const JOBSERVER_VAR: &str = "CARGO_MAKEFLAGS";

#[derive(Default)]
struct Count {
    /// Tokens that exist: in the reserve or held by cargo.
    out: u32,
    /// Tokens that should exist.
    want: u32,
    closed: bool,
}

struct Shared {
    reserve: Reserve,
    count: Mutex<Count>,
    changed: Condvar,
}

/// The tokens of ONE build, none at first: cargo's own job needs none, so a build runs one job until `set_jobs`.
pub struct Tokens {
    shared: Arc<Shared>,
    auth: String,
}

impl Tokens {
    /// `temp` = the build's own temp folder (where a Unix fifo lives). An error = this machine cannot: the build runs
    /// with cargo's own fixed jobs, as if nothing were lent.
    pub fn new(temp: &Path) -> Result<Tokens, String> {
        let (reserve, name) = Reserve::new(temp)?;
        let shared = Arc::new(Shared { reserve, count: Mutex::new(Count::default()), changed: Condvar::new() });
        let taker = Arc::clone(&shared);
        std::thread::spawn(move || taker.take_back());
        Ok(Tokens { shared, auth: format!("-j --jobserver-auth={name}") })
    }

    /// The value of `JOBSERVER_VAR` for the build.
    pub fn auth(&self) -> &str {
        &self.auth
    }

    /// The build may run `jobs` jobs from now on. More: at once. Fewer: each token too many is taken as cargo gives it
    /// back, and cargo keeps one while it has work ready: a loan ends late, never a compiler stopped.
    pub fn set_jobs(&self, jobs: u32) {
        let mut c = self.shared.count.lock().unwrap();
        c.want = jobs.max(1) - 1;
        if c.want > c.out && self.shared.reserve.put(c.want - c.out) {
            c.out = c.want;
        }
        self.shared.changed.notify_all();
    }
}

impl Drop for Tokens {
    fn drop(&mut self) {
        self.shared.count.lock().unwrap().closed = true;
        self.shared.changed.notify_all();
        // The taker may be blocked in the kernel: one token wakes it, it then sees the end.
        self.shared.reserve.put(1);
        // 🛑 Its name goes HERE, never when the taker lets go: this build may start again at once, under the same name.
        self.shared.reserve.unname();
    }
}

impl Shared {
    /// Its own thread: BLOCKED in the kernel for each token too many, never a look now and then, which a hungry cargo
    /// always wins.
    fn take_back(&self) {
        let mut c = self.count.lock().unwrap();
        loop {
            while !c.closed && c.out <= c.want {
                c = self.changed.wait(c).unwrap();
            }
            if c.closed {
                return;
            }
            drop(c);
            let taken = self.reserve.take();
            c = self.count.lock().unwrap();
            if !taken {
                return;
            }
            if c.out > c.want {
                c.out -= 1;
            } else {
                // Wanted again while this waited: given back.
                self.reserve.put(1);
            }
        }
    }
}

#[cfg(unix)]
mod fifo {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    /// One byte a token. Open for reading AND writing: neither end ever waits for the other, nor ends the file.
    pub struct Reserve {
        pipe: File,
        path: PathBuf,
    }

    impl Reserve {
        /// One build at a time holds its directory: a fifo left there by one that was killed is replaced, never added to.
        pub fn new(temp: &Path) -> Result<(Reserve, String), String> {
            let path = temp.join("forge-jobs");
            let _ = std::fs::remove_file(&path);
            let made = Command::new("mkfifo").args(["-m", "600"]).arg(&path).stdin(Stdio::null()).output();
            if !made.as_ref().is_ok_and(|o| o.status.success()) {
                return Err(format!("no fifo at {}", path.display()));
            }
            let pipe = File::options().read(true).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let name = format!("fifo:{}", path.display());
            Ok((Reserve { pipe, path }, name))
        }

        pub fn put(&self, tokens: u32) -> bool {
            (&self.pipe).write_all(&vec![b'+'; tokens as usize]).is_ok()
        }

        pub fn take(&self) -> bool {
            (&self.pipe).read_exact(&mut [0]).is_ok()
        }

        pub fn unname(&self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    const SOON: Duration = Duration::from_secs(20);

    /// What cargo does, on the same reserve: takes a token, blocked until there is one.
    fn takes(t: &Tokens) -> std::sync::mpsc::Receiver<bool> {
        let (tx, rx) = channel();
        let s = Arc::clone(&t.shared);
        std::thread::spawn(move || tx.send(s.reserve.take()));
        rx
    }

    #[test]
    fn jobs_are_added_at_once_and_taken_back_as_cargo_returns_them() {
        let dir = std::env::temp_dir().join(format!("forge-tokens-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = Tokens::new(&dir).unwrap();
        let first = takes(&t);
        assert!(first.recv_timeout(Duration::from_millis(200)).is_err(), "one job needs no token: there is none");
        t.set_jobs(3);
        assert_eq!(first.recv_timeout(SOON), Ok(true));
        assert_eq!(takes(&t).recv_timeout(SOON), Ok(true), "three jobs: two tokens");
        t.set_jobs(1);
        // Cargo returns both; they leave the count and nobody gets them again.
        assert!(t.shared.reserve.put(2));
        for _ in 0..1000 {
            if t.shared.count.lock().unwrap().out == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(t.shared.count.lock().unwrap().out, 0, "the tokens too many were never taken back");
        let next = takes(&t);
        assert!(next.recv_timeout(Duration::from_millis(200)).is_err(), "a token taken back was given again");
        t.set_jobs(2);
        assert_eq!(next.recv_timeout(SOON), Ok(true));
        // The end of the build ends the thread that takes tokens back.
        let left = Arc::downgrade(&t.shared);
        t.set_jobs(1);
        drop(t);
        for _ in 0..1000 {
            if left.strong_count() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(left.strong_count(), 0, "its thread outlived the build");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
