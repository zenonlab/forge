# forge contract

One clause per behaviour; each names the test that goes red if it disappears. Changing a behaviour means
changing its clause in the same commit.

- F1. Settings are read whole before anything runs: machine file, then the project's `forge.conf` winning
  on a repeated key, then `FORGE_<KEY>`; `{name}` substituted. Missing, unknown, repeated or malformed =
  refused (4). Tests: `forge-config` (7 tests), `door::an_unknown_key_is_refused_with_4`.
- F2. ONE arbiter per machine decides under the `lock` (held for the decision only): a build starts with
  as many jobs as its measured need fits in the memory left minus admit's `floor-mb` minus what the running
  builds still reserve minus what the memory door promised to jobs that are not builds (a VM: the door
  counts it, so jobs it would not grant are never chosen; `forge-decide::room`,
  `room_counts_what_the_door_promised_beside_builds`); its whole peak fits = every core; alone = always starts (1 job at least); never
  measured = alone only. Otherwise it waits on the oldest running build's place: "waiting for room: ...",
  the kernel wakes it. Places are kernel locks (one per core) released at death; a note is believed only
  while its place is held. Tests: `forge-decide::the_arbiter_fills_the_machine_and_never_more`,
  `door::an_unmeasured_build_waits_for_the_running_one_and_the_kernel_wakes_it`,
  `door::a_measured_build_starts_beside_a_running_one_with_the_jobs_that_fit`.
- F2b. Need = what a SUCCESSFUL lone build measured on this machine (one job's biggest process, the whole
  peak), kept per project beside the places; a crowded build never overwrites a lone measure. Builds run
  at the lowest priority (`nice -n 19`, BELOW_NORMAL). Tests: `forge-decide::the_need_is_measured_alone_and_never_overwritten_by_a_crowded_build`,
  the door wait test (its first build is its measure).
  A build stopped at its ceiling doubles its per-job need: a GUESS, replaced by the biggest process of the first lone
  build that succeeds and says what it rebuilt, never under what such a build measured before (2026-12-23: 3 858 MB a
  job kept forever for a compiler of about 600, one job of twelve). Tests:
  `forge-decide::a_guess_made_at_a_ceiling_is_replaced_by_the_first_measure`,
  `needs::a_build_stopped_at_its_ceiling_keeps_the_measure_of_the_turn_that_succeeded`.
  The RAM disk inside its ceiling is counted as twice what the last successful build wrote there (256 MB at least),
  never more than the room left on it (`disk_ahead`, 2026-12-23: the biggest growth ever left 1 job of the 7 that
  fitted). A build stopped at its ceiling forgets it and counts the whole disk again; with fewer jobs than the turn
  that failed it asks the same ceiling, otherwise half as much again (`above_hit`). Tests:
  `forge-decide::a_build_sets_aside_the_disk_its_last_one_wrote_never_the_biggest_ever`,
  `forge-decide::a_stopped_build_with_fewer_jobs_asks_the_same_ceiling_again`,
  `needs::a_build_keeps_what_it_wrote_to_the_ram_disk_until_one_is_stopped_at_its_ceiling`.
  Each job is reserved, and given, the memory one job was measured to take: a whole peak caps them only when it holds
  more than its own RAM disk, and a disk cut to the room left there is never taken off it (2026-12-23: a guessed disk
  bigger than the whole gave twelve jobs the memory of one). Test:
  `forge-decide::every_job_is_given_the_memory_one_job_was_measured_to_take`.
  A build near its ceiling is given the room nobody holds WHILE it compiles (admit's `Hold::grow`, asked at each turn of
  its watch, 2026-12-23): it is stopped at its ceiling only when the memory is really taken, or when it takes it faster
  than a turn. Test: `needs::a_build_near_its_ceiling_is_given_more_while_it_compiles`.
  A build STARVED under its ceiling (file pages dropped and read again, almost no CPU) is not killed by the kernel: a
  runner that alone sees its scope MUST end it with `ceiling-exit`, so it starts again with more room; on native
  Linux F2c reads it from PSI.
- F2c. Memory pressure (memory left under admit's `floor-mb`, or Linux PSI full avg10 above 1 %): the youngest
  build gives way ("GAVE WAY: ...", its tree stopped, admitted again with the same jobs, or half alone);
  an older one keeps its work; alone with 1 job = cut (7) only when full avg10 stays at 60 % for 30 s
  (systemd-oomd's defaults) or, with no kernel stall reading (Windows, macOS), its reserve is eaten; else it
  keeps going. Linux: every build runs with `oom_score_adj` 1000 (the kernel's first victim). Tests:
  `door::the_build_is_the_kernels_first_victim_on_memory_exhaustion`,
  `forge-decide::under_pressure_the_youngest_gives_way_and_a_lone_build_shrinks`,
  `forge-decide::a_lone_build_is_cut_only_where_the_os_own_killer_would_act`,
  `forge-decide::pressure_is_what_the_kernel_says_never_a_guess`; the wiring: measured (README, Memory).
- F3. A build drive that does not exist = "REFUSED: drive <root> of <target> does not exist", 4.
  Test: `door::a_missing_drive_is_refused_by_name` (Windows). With `bring-drive` set: memory short = never
  run, refused (4) "not brought back while memory is short"; else run, its line printed, the drive checked
  again ("still does not exist after bring-drive", 4). Test:
  `door::a_missing_drive_is_brought_back_by_the_machine_command_only_when_memory_allows` (Windows).
- F4. cargo runs in `workdir` with CARGO_TARGET_DIR, TEMP, TMP and TMPDIR set; its exit code passes
  through; killed by a signal (Unix) it answers 128 + the signal and says so by name, never a silent 1
  (`forge_os::ended`, the decision is admit's). Proven by every project's build (journal lines `cargo ... => <code>`),
  tests `a_command_answers_its_code_and_a_signal_never_answers_one`, `no_source_of_forge_reads_an_end_by_hand`.
- F5. Over `budget-s`: cargo's own process tree is stopped (Windows `taskkill /T`, Unix its process
  group), "OVER BUDGET: cargo <args> ran past N s; its own process tree was stopped", 6. Never a wide
  kill. Test: `door::over_budget_stops_cargo_and_exits_6_with_the_former_message`. Time spent waiting at
  the memory door is never the build's: it is taken off the budget (`forge_decide::over_budget`, test
  `a_wait_at_the_door_never_counts_in_the_budget`).
- F6. A crossed floor evicts idle build directories under `evict-root`, least recently built first, never
  the project's own nor `tmp`, freed bytes counted before deletion; still crossed with nothing left =
  refused (4) before start, cut (7) during the build; a watch turn that evicted something never cuts. RAM alone still
  short before start is NOT refused by forge: the memory door judges it (it waits, bounded, for what others hold;
  `door::the_memory_door_refuses_a_build_the_machine_cannot_hold`).
  Tests: `forge-decide::eviction_takes_the_oldest_idle_first_and_never_the_project_itself`,
  `door::eviction_takes_idle_projects_oldest_first_then_refuses_with_4`.
- F6b. A build holds its build directory's `.forge-building` file LOCKED (kernel file lock) for its whole
  life. An eviction locks that file first and keeps it while deleting; a lock it cannot take means a build
  is running there: nothing is deleted. The file and its directory are NEVER removed (a kernel lock belongs to
  the file: a build waiting on a removed marker would hold a lock no later evictor sees); an evicted directory
  stays empty but for it and is never listed idle again (`forge_os::only_marker`). A build creates what it
  needs inside its directory (its temporary folder) only once it holds the lock. Any other evictor of the
  machine follows the same rule. Model `spec/Building.tla` (TLC: no evictor deletes a running build's files);
  `BuildingUnlink.cfg` and `BuildingTempFirst.cfg` MUST fail. Tests:
  `forge-os::eviction::a_directory_a_build_holds_is_never_evicted_and_an_idle_one_goes_whole`,
  `a_build_waiting_on_an_eviction_holds_the_marker_every_later_evictor_tries`.
- F6c. `forge --evict-idle` is the machine's ONLY evictor outside a build (Windows service, Linux timer call it):
  machine file alone (no forge.conf), floors clear = nothing touched, else idle directories oldest first,
  never `tmp`, never a held one (F6b). What it did goes to stderr, « nothing to do » to stdout. Test:
  `door::evict_idle_gives_room_back_with_no_build_and_never_touches_a_held_directory`.
- F6d. The idle build directories are ONE lease of the memory door (`forge build dirs`), kept by
  `admit hold --stops-when-idle` (admit next to forge, else on the PATH; absent = refused, said), declared again by
  `forge --evict-idle` when their size moved by a quarter or 256 MB, ended when under 64 MB, the old keeper ended
  before a new one starts. A waiting request makes it run `forge --evict-idle all`: every idle directory goes, a held
  one never. The keeper outlives the watcher (Windows detached and out of its job when allowed, Linux its own
  transient unit). Test: `forge-decide::idle_build_dirs_are_a_door_lease_declared_again_only_when_they_moved`.
- F6e. PARK: with `park <folder>` (and `park-max-mb` above 0), every eviction (F6c, F6d, a build making room)
  first syncs the directory, under its lock (F6b), to `<park>/<name>`: a file is written only when absent or
  different in size or time, deleted when gone, `incremental`/`tmp`/marks never; then the whole park is kept
  under `park-max-mb`, oldest parked first, never the one just parked. A build that finds its directory without
  any artifact restores it from its park first. A failed park never blocks the eviction. Tests:
  `forge-decide::parking_never_rewrites_what_the_park_already_holds`, `the_park_is_capped_oldest_first_never_the_one_just_parked`,
  `forge-os::a_park_writes_only_what_changed_and_keeps_times`, `door::an_evicted_build_directory_is_parked_and_comes_back_at_the_next_build`.
- F7. A floor this OS cannot read is said once at start, never guessed. Test:
  `forge-decide::a_floor_is_crossed_only_when_watched_and_known`.
- F8. A successful build over `ceiling-mb` (without `incremental`) = 5, the ceiling never raised by forge.
  Known, not proven by a test yet (BACKLOG).
- F9. Library cache: restored only into an empty build directory, rewritten only when its fingerprint
  changes, written beside then renamed, never `incremental`. Tests: `forge-decide` fingerprint and
  cache-exclusion tests; the restore/rewrite path is known, not proven by a test yet (BACKLOG).
- F10. After each build the `.forge-last` stamp is written (eviction age) and one journal line is
  appended beside the build directories, the journal halved past 256 KiB.
- F11. `runner` replaces cargo (cargo arguments appended); every child sees `FORGE_LOCK_HELD=<place>` and
  `CARGO_BUILD_JOBS=<jobs>`, and on Windows `WSLENV` carries both across WSL. Test: `door::the_runner_replaces_cargo_and_is_told_the_lock_is_held`.
- F11b. Every child also sees `FORGE_REPORT=<file>` (a path: `WSLENV` `/p` translates it), absent at each turn's
  start. A runner that measures what forge cannot see (a WSL rustc, a tmpfs target) writes one `key MB` a line:
  `process-peak-mb` (its biggest process = one job's cost) and `ram-disk-mb` (what the build wrote to a RAM disk
  counted inside its own ceiling). After a successful build the report IS the measure: never `took / jobs`,
  which holds that disk (a 12-core machine built on one job). The disk is NEVER asked up front: the ceiling's
  floor is the jobs alone, its top leaves room for the disk, and the kernel ceiling bounds the build (under-asking
  is safe, over-asking refused builds that fit). One weight is KNOWN, never guessed: what a door job named by `needs`
  held, when it is gone, is read back before cargo starts; it is in the floor (`with_read_back`, learnt from the last
  build that read it back, tests `what_must_be_read_back_is_in_the_floor_above_the_jobs`,
  `needs::a_zone_to_read_back_weighs_in_the_first_ceiling_asked`). The runner also reports on its `ceiling-exit` code: a build killed
  AT its ceiling grows the disk part by what the disk took there (twice), the jobs by what was left, never the
  disk counted as jobs. The first report replaces a per-job need measured without one. `ram-disk-free-mb` = the room that disk has left once the build is over (its size cap minus what
  it holds), kept as the LATEST value: every admission asks at most that room for the disk (`bounded_by_disk`),
  the stored need never lowered by it. `rebuilt-units` = how many units the runner's cargo recompiled (its target is not
  in forge's sight): without it a runner's rebuild is said « unknown », never « nothing » (F23). An unknown key or a non-number refuses the whole report, said, measured
  without it. Tests:
  `forge-decide::a_ram_disk_never_asks_more_than_the_room_it_has_left`,
  `door::a_runner_report_sets_one_jobs_cost_and_its_ram_disk`,
  `forge-decide::an_in_ceiling_ram_disk_is_paid_once_never_per_job`,
  `forge-decide::a_runner_report_measures_what_forge_cannot_see`.
- F12. Under a floor, after eviction gave nothing: `make-room` commands in order, measured after each;
  before start, still crossed = refused (4) naming make-room; during the build the first turn that made
  room never cuts, a later one that did not clear the floor cuts (7). Tests:
  `door::make_room_runs_before_a_floor_refusal_and_is_named`,
  `forge-decide::making_room_grants_one_turn_of_grace_then_cuts`.
- F13. `forge --hold-lock` reads only the machine file's `lock` (`FORGE_LOCK` wins), is admitted by the
  arbiter as a never-measured build (alone; the kernel wakes it, no polling), prints `HELD <jobs>` (the
  arbiter's jobs, applied by the cargo wrapper), holds its
  place until stdin closes. A `FORGE_LOCK_HELD` naming a place is believed only while that place is held, asked
  of the kernel before any setting is read (`HELD (by forge)`, no machine file needed); a stale one takes a place.
  On Unix the lock file is opened for reading when it exists, so every user shares it. Tests:
  `door::hold_lock_holds_until_stdin_closes_and_believes_a_claim_only_while_held`,
  `forge-config::the_machine_lock_is_read_alone_and_the_environment_wins`; the cargo wrapper on native
  Linux: CI job `cargo-lock` (tools/cargo-lock-test.sh, also run under WSL).
- F14. The machine file's `linux` says how THIS machine runs a Linux command (`none` = directly, on a Linux
  machine; a prefix such as `wsl -d <distro> -u root --` under Windows); missing = refused (4). `{linux}` in
  any value becomes that prefix, so one project file builds on every machine. Test:
  `forge-config::linux_names_how_this_machine_runs_a_linux_command`.
- F15. Every build is born through the memory door (`admit::run`, zenonlab/admit): started only if memory
  left covers every running job's ceiling, the reserved processes, its own ceiling (forge_decide::ceiling,
  sized under the door's lock) and the floor; it waits while others run; refused = exit 4 « REFUSED by the
  memory door »; held under that ceiling by the kernel. A build that fails AT its ceiling grows its need and
  starts again; so does a runner that exits with its `ceiling-exit` code (it applied `ADMIT_CEILING_MB` where
  forge's kernel ceiling cannot see, e.g. a WSL scope). A successful build never lowers the whole need
  (`forge_decide::measured_need`). On a RAM-disk target (`ram-target yes`) the door also holds what the build
  writes there (admit `beside_mb` = `forge_decide::beside_mb`, from the growth of the build directory's OWN tree measured by each
  successful build through `forge_os::record_own_growth` alone, never the drive's free space that every other build also
  moves, never lowered, 0 included; a build whose disk lives inside its own ceiling is never held a
  RAM-disk floor beside it: twice what it measured, 0 included). The build carries the machine's `priority` (admit rank, always
  yielding): a more important job waiting at the door makes it give way AT ONCE (woken by the kernel: the ask is a ledger write, admit `LedgerWake`; floors stay judged once a second), and it starts again
  once that job is done. It names the door jobs it NEEDS (`needs`, admit `Request::needs`): a lease holding its
  own build zone is never asked to stop for it, even while it waits (2026-12-19: a waiting build released its own
  zone, refilled it, then waited 3 h for the room it took). Tests: `forge-config::needs_names_the_door_jobs_a_build_needs`,
  `forge-os::a_build_asks_its_memory_and_cores_yields_and_names_cargos_jobs`. Under Windows a runner `wsl -d <distro> ...` is told `FORGE_WSL_SCOPE=forge-<pid>`, the
  systemd scope it MUST run its build in, and the door reads that scope's memory (admit `wsl_unit`) instead of
  counting the whole ceiling while the same pages sit in the WSL pool; any other runner is counted whole.
  A runner `wsl` / `wsl.exe` that names no scope is refused by the door itself (admit `wsl_job_unnamed`).
  Tests: `forge-decide::a_wsl_runner_names_its_scope_and_nothing_else_does`,
  `door::a_build_gives_way_to_a_more_important_job_and_starts_again_after_it`, `door::a_ram_disk_growth_is_this_targets_own_never_a_neighbours_and_never_lowered`, `door::the_memory_door_refuses_a_build_the_machine_cannot_hold`,
  `door::a_build_that_hits_its_memory_ceiling_grows_its_need_and_starts_again`,
  `door::a_runner_that_says_it_hit_its_ceiling_grows_its_need_and_starts_again`,
  `forge-os::door_guard::the_build_is_born_through_the_memory_door_only`.
- F15b. The same door counts CORES (admit DESIGN.md section 10, never a second judge): a build declares 1 to its
  jobs; the door writes what fits beside jobs as important in `ADMIT_CORES` AND `CARGO_BUILD_JOBS` (the door's
  number wins over forge's). Cores held by such jobs: forge says « waiting for cores » and waits (never exit 4,
  never make-room: nothing to free). A forge inside a door job (inherited `ADMIT_CORES`) gets its parent's cores.
  Test: `door::a_build_declares_its_cores_waits_for_them_and_cargo_gets_the_doors_count`.
- F16. A caller that ends while forge WAITS (machine lock, place or memory door) ends forge: exit 7 « CUT: the
  caller ended while this build waited », its place and door claim released by the kernel. A build already running
  is let finish (its incremental work is kept). Windows: the caller's process handle waited on by the kernel, a
  parent born after forge = a reused pid = gone (WSL ends a Windows program, never its children). Unix: the
  caller's process group carries forge (declared, not proven). Tests: `forge-os::win::tests::a_process_end_is_seen_by_the_kernel_and_its_parent_is_named`,
  `caller_guard::the_caller_watch_is_armed_before_the_first_wait`.
- F17. THE TRINITY, rule 3 (2026-12-20): no wait of forge is endless, and a build that waits holds nothing.
  Every wait (a place of the arbiter, the memory door, its cores) ends at the door's ONE limit `wait-limit-s`
  (admit's machine file, default 600 s, read by `forge_os::wait_limit_s`): past it forge exits 3, its line opening
  with `admit::decide::GAVE_UP` (« gave up after N s of waiting »), and whoever held the room keeps it. While a
  build waits at the door its place reserves 0 MB (`door_wait`, the ONE waiting call); once admitted it writes back
  its reservation, its start time (the youngest gives way) and `alone` read again (a crowded need stays provisional).
  A build that waits at the door RUNS NOTHING (2026-12-23): its place says 0 job, no arbiter counts it (`building`), an
  unmeasured build starts beside it, and going to wait wakes, by the kernel, every build that waited for it (a second
  lock per place, held only while the build runs).
  A build waiting for a place wakes with WHICHEVER build ends first (`PlaceWatch`), never the oldest alone; a second
  build of the same project waits for its directory under the same limit, the wait declared to the door's reports
  (`hold_directory`), so a caller that times the build takes it off.
  Tests: `forge-decide::a_wait_past_its_limit_exits_unknown_never_refused`, `forge-os::a_wait_for_a_place_ends_at_its_limit`,
  `a_wait_for_a_place_ends_with_whichever_build_ends_first`,
  `a_build_that_waits_at_the_door_wakes_the_others_and_counts_for_nothing`,
  `needs::an_unmeasured_build_never_waits_for_one_that_waits_at_the_door`, `a_wait_for_a_build_directory_ends_at_its_limit_or_with_its_holder`,
  `needs::a_second_build_of_a_project_starts_when_the_first_ends`,
  `forge::a_build_waits_at_the_door_only_through_door_wait`.
- F18. ONE list of keys (2026-12-20): `forge_config::KEYS` splits into `REQUIRED` and `OFF` (each optional key's
  ONE off value), every key in exactly one. `forge --fill-machine <file>` appends the missing `OFF` keys (text
  otherwise kept byte for byte, written aside then renamed) and refuses by name a missing required machine key;
  `forge --install forge` runs it with the binary it installed, so binary and machine file change together. No
  test, script or installer writes the list of keys again. Tests: `forge-config::every_key_is_required_or_has_an_off_value`,
  `door::an_evicted_build_directory_is_parked_and_comes_back_at_the_next_build` (the CLI completes a file).
  A key that left forge is in `RETIRED` with its new owner: `--fill-machine` takes its line out and says it, every other
  reading refuses it by that name. `floor-ram-mb` (2026-12-23): the memory kept for the human is admit's `floor-mb`, ONE
  reserve per machine (`forge_os::ram_floor_mb`); two copies disagreed on Linux (256 here, 3072 there), so builds were
  sized on one and judged on the other. Tests: `forge-config::a_retired_key_leaves_the_machine_file_and_is_refused_with_its_owner`,
  `door::the_ram_floor_is_the_memory_doors_own`.
- F6e (addition). Before a whole machine stops (Windows service stop or shutdown, Linux shutdown), its caller runs
  `forge --evict-idle all`: every idle directory is parked before the RAM disk goes.
- F19. Every successful build ends with `rebuilt: <profile> N of M units` (or `rebuilt: nothing`), read from cargo's
  fingerprints in either of its layouts (`.fingerprint/<unit>`, or `build/<package>/<hash>/fingerprint` since cargo 1.100;
  test `a_unit_is_counted_wherever_this_cargo_keeps_its_record`), and compares itself with the project's last successful build (`<project>.last`: its key and the
  newest source at its start). Units rebuilt with no newer source are said and journaled: `REBUILT WITHOUT A
  CHANGE` with the same key (`forge_decide::build_key`: verb, packages, features, profile, target; `test` and
  `build --tests` alike), `rebuilt without a source change … arguments moved from … to …` otherwise. Tests:
  `a_build_key_keeps_what_decides_the_units_and_nothing_else`, `a_rebuild_with_no_newer_source_is_said_with_its_cause`.
- F20. An installed binary has no stale copy (2026-12-20). `forge-mirrors.conf` beside the installed binary
  (`forge_decide::MIRRORS_FILE`) lists the folders that keep copies, `<folder> | <command>` per line (`parse_mirrors`).
  `forge --install` ends by comparing `<folder>/<binary>` with what it installed: absent or same bytes = nothing, otherwise the command
  runs once and the copy is compared again; still different = `MIRROR STALE`, exit 4 (`mirror_step`). Test:
  `a_mirror_is_refreshed_once_and_a_stale_one_after_it_fails_the_install`.
- F21. A git pin moves by one command (2026-12-20). `stack bump <crate>` reads the published HEAD of the pin's url,
  rewrites that one `rev` (`stack_plan::manifest_with_rev`), runs `cargo update -p <crate>` and checks the lock
  builds that commit (`lock_builds`); any failure puts the manifest back. A pin moved by hand stays refused by
  `stack check` (stale pin), and so is a pin written in any manifest but the root's: nobody would move it.
  Tests: `a_pin_moves_to_the_published_commit_and_only_its_line_changes`, `a_commit_is_pinned_in_the_root_manifest_only`.
- F22. A hook carries its execute bit in git (2026-12-22). Git on Linux and macOS ignores a hook recorded `100644`:
  the checks before a commit vanish there without a word, and Windows never shows it. `stack check` names each one
  (`stack_plan::hooks_not_executable`, read from `git ls-files -s`, never from the disk); `stack install` records the
  bit. `stack fleet` checks it in EVERY repository met, Rust or not, and in the one a given folder lives in, each
  read from its own index (the caller's `GIT_*` repository variables are dropped). Tests:
  `a_hook_without_its_execute_bit_is_named`, `a_hook_recorded_without_its_execute_bit_turns_the_check_red`,
  `a_repository_without_rust_has_its_hooks_checked_by_the_fleet`. A linked copy (worktree, the bench's mutants) whose repository is met too is
  not judged a second time: `a_linked_copy_is_judged_only_where_its_repository_is_not`.
- F23. A build with nothing to recompile never asks a compilation's memory (2026-12-22: a bench step with 0 units to
  rebuild asked 3.6 GB, a neighbour's build zone was written out then read back, twice in one bench). Nothing to
  recompile = same key as the last successful build, no newer source, artifacts in place (`nothing_to_rebuild`); a
  runner's are in place only while every door job named by `needs` is held (`all_held`: a zone given back must be read
  back, test `needs::a_build_whose_needed_lease_is_gone_asks_the_full_need_at_once`). Such
  a build asks the project's IDLE need, measured by its own earlier idle builds and kept apart (`<project>.idle`);
  never measured or not smaller = the full need (`idle_applies`). A wrong guess costs one restart, never a failure:
  stopped at its idle ceiling, the build starts again with the full need (`idle_after_hit`). A build that recompiled
  anything never writes the idle need. Tests: `forge-decide::nothing_to_rebuild_needs_the_same_key_no_newer_source_and_the_artifacts`,
  `an_idle_need_is_asked_only_when_measured_and_smaller`, `needs::a_build_with_nothing_to_recompile_never_asks_a_compilations_memory`,
  `needs::an_idle_build_stopped_at_its_ceiling_starts_again_with_the_full_need`.
- F24. An install is refused only for a source cargo has NOT judged (2026-12-23). A binary older than a source is stale,
  unless a green release build of the WHOLE project (`builds_every_release_binary`: a closed list of arguments, no part
  chosen) started with that source already there: cargo then said it enters no binary (a test file, a lock line). The
  newest source that build saw is kept as `<project>.release`. Tests: `a_source_cargo_already_judged_never_blocks_an_install`,
  `only_a_whole_release_build_vouches_for_every_binary`, `needs::an_install_trusts_a_whole_release_build_that_had_nothing_to_rebuild`.
- F25. A build started with fewer jobs than this machine gives it when free says it in its caller's wait report
  (`ADMIT_WAIT_REPORT`, line `cores <granted> <asked>`, written by admit alone, once the build has STARTED: a wait at the door may change its jobs): a bench that cuts it at a limit names
  the machine's load, never the code. `asked` = `idle_jobs` (all RAM less the door's floor), never every core: a build
  too big for twelve jobs is not short. Test: `forge-decide::a_grant_is_compared_with_what_the_whole_machine_would_give`.
- F26. `stack publish` refuses a tree one of whose tests has no green that still holds (2026-12-23; paid three times: a
  test known red here was published, the public CI said it). It asks `assay proven` (assay C38), which judges HEAD's
  tree with the marks and the selector of the bench itself; only exit 0 publishes, an answer that cannot judge is
  refused. Decision `stack_plan::proof_refusal`; test `a_publication_needs_every_test_green_on_the_committed_code`.
  A red CI none of whose bad jobs ever got a machine (0 step played, `never_taken`) judged nothing: said by name, let
  through (test `a_ci_job_no_machine_took_is_not_a_red_and_one_that_played_is`).
- F27. On a machine that installed the door, a cargo NOT started by forge is refused by cargo itself, whoever starts it
  (2026-12-23; a `cargo.exe` typed or scripted on Windows was counted by nobody). `forge --install cargo-through-forge
  <folder>` writes `build.rustc-wrapper` into the user's cargo config (`with_door`: never over another wrapper); cargo
  then runs that program instead of the compiler: it answers questions (`only_asks`: version, targets) and refuses the
  rest. forge lifts it for its own builds by an empty `RUSTC_WRAPPER` (cargo's documented « no wrapper »), only when the
  config names this door and the caller chose no wrapper. `forge --status` says whether it is set, `stack fleet` is red
  once it left the config. Under WSL a cargo in a folder of the PC reads that same config: the Linux wrapper
  (tools/cargo-lock.sh), which holds a place already, lifts the Windows door there and keeps a wrapper the caller named
  (tools/cargo-lock-test.sh, check 5). Known limits: a bare `rustc`, and a project whose own cargo config names another wrapper.
  Tests: `cargo_door::a_cargo_outside_forge_is_refused_and_the_same_build_by_forge_passes`,
  `installing_the_door_sets_it_and_the_status_says_it`, `a_door_taken_out_of_the_config_is_said`.
- F28. A running build gets the cores the others leave (2026-12-23; its jobs were fixed at its start: one started beside a
  VM kept 1 job on twelve idle cores after the VM ended). What the door gave stays guaranteed; its share of what no door
  job holds is LENT on top (`forge_decide::jobs_with_loan`), read at each ledger change (kernel) and each watch turn.
  forge holds cargo's jobserver (`forge_os::Tokens`: a named semaphore on Windows, a fifo on Unix, `CARGO_MAKEFLAGS`).
  Never more jobs than the ceiling ALREADY given holds at the measured need: no memory is asked for a loan. Nothing lent
  when unmeasured, under memory pressure, or once this run failed at its ceiling. Taken back as cargo returns its tokens,
  and cargo keeps one while it has work ready: a loan ends late, no compiler is ever stopped for it, the kernel's weight
  by rank serves the more important job meanwhile. A WSL runner started from Windows holds the tokens itself, the
  semaphore does not cross (`forge_decide::far_runner`: its command starts through `bash -s --`, `far-jobs.sh` on its
  standard input, then one count a line: a pipe, nothing looked at); a runner whose command cannot be found in its words
  keeps cargo's fixed jobs. Tests: `a_far_build_starts_through_the_shell_that_holds_its_tokens`,
  `a_far_runner_reads_its_script_then_one_count_a_line`, `a_far_build_holds_what_was_last_said_and_its_end_is_its_own`, `idle_cores_are_lent_and_what_the_door_gave_is_never_taken_back`,
  `a_loan_never_passes_the_memory_the_door_gave`, `jobs_are_added_at_once_and_taken_back_as_cargo_returns_them`,
  `lend::a_running_build_gets_the_cores_a_finished_job_leaves` (the real cargo).
- F29. The stack's hook line runs, and says nothing it should not (2026-12-23). A line that starts with `exec` replaces the
  shell: the stack's line goes above it, and one left below counts as missing. A public repository without
  `stack.publishUrl` (pushed straight by its owner) gets a line and a `stack.conf` without the stack's own address, and a
  contributor without `stack` still commits there; everywhere else no `stack` on PATH is a refusal. `stack check` takes
  either form. Tests: `the_stack_line_never_sits_below_an_exec`,
  `a_public_repository_pushed_by_its_owner_never_names_the_publisher`.
- F30. A build's tree is ended by the kernel's own call, never by the `kill` program (2026-12-23). A build
  that ended green ends its process group, so that nothing the build started outlives it; forge's own guard did so with
  `kill -KILL -<group>`, which the `kill` of Ubuntu 24.04 (procps 4.0.4) reads as `-1`: as root, every process of the
  machine. Since 2027-01-01 the memory door alone ends a job's tree (its keeper, `kill 0` of a shell
  that has no number to read wrong); any other group: `admit::end_group` / `admit::end_one`, whose target is never 0, 1, -1 nor a number too big for a
  pid. Tests: `a_green_build_ends_what_it_left_behind_without_the_kill_program` (the real binary with another `kill`
  first on PATH; the CI plays it again as root on Ubuntu); shared gate `group-kill` (assay C21).
- F31. One command carries a published project through every project that pins it (2026-12-23; the by-hand chain published
  forge twice on an older admit). `stack release` orders the projects (`release_order`: each after all it pins, a circle
  refused), then plays for each the first step it owes, in one order: move, prove, mutate, publish, install
  (`next_step`); facts are measured again after each, a step that changed nothing is refused (`step_to_play`). A move that
  fails puts the project back; uncommitted work is never touched; work of its own is never published under a written
  message (`pure_move`). A project is carried by one release at a time (kernel lock in its `.git`): two at once put back
  each other's pins, the second is refused by name
  (`a_second_release_of_a_project_is_refused_while_the_first_is_at_work`). Tests: `a_project_owes_its_steps_in_one_order_and_none_is_skipped`,
  `a_release_moves_and_commits_a_user_then_stops_at_the_proof_it_cannot_have` (real repositories, real cargo).
- F33. A known flaw of a third-party library is said, and never published (2026-12-26: three of `serde_json` lay in three
  projects, and only the one whose CI asked would have told). The judge is `cargo-deny` and the RustSec base, asked for
  every lock git tracks; an accepted flaw lives in the project's own `deny.toml` with its reason, no list here. An
  answer that names nothing and is not green, an absent `cargo-deny`, a silence of two minutes: « not judged », a red.
  `stack publish` refuses on it. An advisory appears without any change of ours, so the fleet (`--flaws <file>`) has one
  look a day made apart, reads the last one, looks again while it is red, and is red when the look has not run for
  seven days. Tests: `every_known_flaw_is_named_with_its_remedy_and_an_unreadable_answer_is_red`,
  `a_look_is_made_once_a_day_again_while_red_and_a_lost_one_is_said`,
  `a_flaw_is_red_kept_for_the_fleet_and_a_missing_judge_too` (the real binary, a stand-in judge).
- F34. A public project shows its papers (2026-12-26: five public repositories, none said whom to tell of a flaw). README,
  LICENSE and SECURITY.md are tracked at its root, or `stack check` and the fleet are red; `stack install --public` writes
  SECURITY.md (no address in it: the publisher's is in git's history), never a licence, which its author chooses. A
  private project owes none. Tests: `a_public_project_shows_its_three_papers_and_a_private_one_owes_none`,
  `a_public_repository_without_its_security_page_is_red_until_it_is_tracked` (the real binary).
- F35. Work that exists on one disk only is said, and copied (2026-12-26: 23 projects held commits no remote had, one of
  them 411; one lost disk lost them all). `stack copies [--into <file>] <place> <folder>...`: every repository whose
  branches hold a commit no remote has is fetched into `<place>/<name>.git`, a bare repository git keeps up to date (only
  what is new is written; a rewritten branch leaves its commits in the copy's reflog). It FETCHES, so no hook of the
  project plays, and nothing leaves the machine. Two repositories of one name, a git that does not answer, a place that
  cannot be written, a copy on the project's own disk (`forge_os::same_volume`), a branch git's fetch left out without an error (the copy is read
  back, `branches_not_copied`; a project cloned with a part of its history is asked for as such): a red. The fleet (`--copies <file> <place>`) has it made once a day apart, as F33's look. Tests:
  `only_what_no_remote_holds_is_owed_and_nothing_unread_or_overwritten_is_silent`,
  `commits_that_exist_here_only_get_a_second_copy_kept_up_to_date` (the real binary).
- F32. A project's Linux build is forge's, never a conf and a script copied in each repository (2026-12-23: three copies).
  First argument `--linux`: the same project, named `<name>-linux` (its own need, lock and directory), its cargo run by
  this machine's `linux` command into `/dev/shm/<name>-linux`. `--linux --install <binary> <folder>` copies the release
  binary there through the same command, refused when a source is newer than the last whole release build. A project whose
  runner already goes through `{linux}` is refused. Between two builds its directory is a lease of the memory door
  (`<name>-linux build directory`, declared after each build when its size moved): a waiting request gives it back, never
  under a running build (it `needs` it). Its keeper outlives forge: on Windows forge's job lets out the one child that asks
  (`start_outliving`), a build never (2026-12-23: the lease died with the forge that declared it). Tests:
  `what_must_outlive_a_bound_process_does`,
  `a_linux_build_is_the_same_project_through_this_machines_linux`,
  `a_linux_binary_is_installed_through_the_machines_linux_never_older_than_its_sources`.
