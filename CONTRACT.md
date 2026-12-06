# forge contract

One clause per behaviour; each names the test that goes red if it disappears. Changing a behaviour means
changing its clause in the same commit.

- F1. Settings are read whole before anything runs: machine file, then the project's `forge.conf` winning
  on a repeated key, then `FORGE_<KEY>`; `{name}` substituted. Missing, unknown, repeated or malformed =
  refused (4). Tests: `forge-config` (7 tests), `door::an_unknown_key_is_refused_with_4`.
- F2. One build at a time on the machine: the lock is taken without waiting; held = "REFUSED: another
  RAM-disk build holds <lock>", 4, before cargo starts. A Windows mutex abandoned by a dead holder is
  taken. Test: `door::a_held_lock_refuses_with_4_before_cargo_starts`.
- F3. A build drive that does not exist = "REFUSED: drive <root> of <target> does not exist", 4.
  Test: `door::a_missing_drive_is_refused_by_name` (Windows).
- F4. cargo runs in `workdir` with CARGO_TARGET_DIR, TEMP, TMP and TMPDIR set; its exit code passes
  through. Proven by every project's build (journal lines `cargo ... => <code>`).
- F5. Over `budget-s`: cargo's own process tree is stopped (Windows `taskkill /T`, Unix its process
  group), "OVER BUDGET: cargo <args> ran past N s; its own process tree was stopped", 6. Never a wide
  kill. Test: `door::over_budget_stops_cargo_and_exits_6_with_the_former_message`.
- F6. A crossed floor evicts idle build directories under `evict-root`, least recently built first, never
  the project's own nor `tmp`, freed bytes counted before deletion; still crossed with nothing left =
  refused (4) before start, cut (7) during the build; a watch turn that evicted something never cuts.
  Tests: `forge-decide::eviction_takes_the_oldest_idle_first_and_never_the_project_itself`,
  `door::eviction_takes_idle_projects_oldest_first_then_refuses_with_4`.
- F7. A floor this OS cannot read is said once at start, never guessed. Test:
  `forge-decide::a_floor_is_crossed_only_when_watched_and_known`.
- F8. A successful build over `ceiling-mb` (without `incremental`) = 5, the ceiling never raised by forge.
  Known, not proven by a test yet (BACKLOG).
- F9. Library cache: restored only into an empty build directory, rewritten only when its fingerprint
  changes, written beside then renamed, never `incremental`. Tests: `forge-decide` fingerprint and
  cache-exclusion tests; the restore/rewrite path is known, not proven by a test yet (BACKLOG).
- F10. After each build the `.forge-last` stamp is written (eviction age) and one journal line is
  appended beside the build directories, the journal halved past 256 KiB.
- F11. `runner` replaces cargo (cargo arguments appended); every child sees `FORGE_LOCK_HELD=<lock>`, and
  on Windows `WSLENV` carries it across WSL. Test: `door::the_runner_replaces_cargo_and_is_told_the_lock_is_held`.
- F12. Under a floor, after eviction gave nothing: `make-room` commands in order, measured after each;
  before start, still crossed = refused (4) naming make-room; during the build the first turn that made
  room never cuts, a later one that did not clear the floor cuts (7). Tests:
  `door::make_room_runs_before_a_floor_refusal_and_is_named`,
  `forge-decide::making_room_grants_one_turn_of_grace_then_cuts`.
- F13. `forge --hold-lock` reads only the machine file's `lock` (`FORGE_LOCK` wins), waits for the lock
  (the kernel wakes it, no polling), prints `HELD`, holds until stdin closes. A `FORGE_LOCK_HELD` naming
  this lock is believed only while the lock is held (`HELD (by forge)`); a stale one takes the lock.
  On Unix the lock file is opened for reading when it exists, so every user shares it. Tests:
  `door::hold_lock_holds_until_stdin_closes_and_believes_a_claim_only_while_held`,
  `forge-config::the_machine_lock_is_read_alone_and_the_environment_wins`; the cargo wrapper on native
  Linux: CI job `cargo-lock` (tools/cargo-lock-test.sh, also run under WSL).
- F14. The machine file's `linux` says how THIS machine runs a Linux command (`none` = directly, on a Linux
  machine; a prefix such as `wsl -d <distro> -u root --` under Windows); missing = refused (4). `{linux}` in
  any value becomes that prefix, so one project file builds on every machine. Test:
  `forge-config::linux_names_how_this_machine_runs_a_linux_command`.
