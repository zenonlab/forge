# forge: work list (order = execution order; a line leaves in the commit that finishes it)

Finish line of forge: every Rust project of the fleet compiles through `forge`, no other compile script
exists, a guard refuses a build outside it, and the RAM disk never cuts a build while an idle project
sleeps on it.

## Done (06/12, forge v0.1)
- [x] Inventory of every capability of the scripts replaced (below).
- [x] Workspace: forge-config, forge-decide (pure), forge-os (only OS knowledge, Windows FFI), binary.
- [x] Two-layer settings (machine file + project forge.conf + FORGE_<KEY>), every key required.
- [x] Lock, drive refusal, budget with the tree stopped, floors + eviction + cut, ceiling, library cache,
      stamp, capped journal; exit codes 4/5/6/7; CONTRACT.md F1-F10.
- [x] assay, banc, ctxroute-policies, ctxroute-rs build through forge; their compile-in-ram.ps1 deleted;
      each proven by a real build (journal `forge.journal` in the evict root); forge builds itself.
- [x] Fleet docs: forge.md (injected on cargo build/test/check), assay.md, compilation-zero-ssd.md, skills.
- [x] `stack` (06/12): install/check of what every Rust project carries (forge, the shared gates before
      every commit, English where declared, hooks). Installed and green on the 7 Rust projects: arch-config,
      assay, banc, ctxroute-policies, ctxroute-rs, forge, nekora; a removed hook line is red (seen).
- [x] Linux: every test of the workspace green in WSL Arch (17 passed, 06/12); stack and forge in
      /usr/local/bin there.
- [x] A build dies with forge, however forge dies (06/12). Measured before: on native Arch, `timeout` ended
      forge and its cargo (own process group) ran 50 s more, the next build blocked on the directory lock.
      Unix: a guard born first leads the build's process group and kills it on its pipe's EOF; Windows: forge
      sits in a KILL_ON_JOB_CLOSE job object. Door test `killing_forge_stops_its_build_tree` (SIGKILL /
      TerminateProcess) seen red, then green 5/5 on Windows and native Arch; the real case replayed: 0 cargo left.
- [x] The whole coquille through forge on native Arch (06/12): the bench VM's image in a 6 GB proof machine,
      the same forge.conf, `build --tests --bin coquille`: exit 0 in 116 s, build zone 3260 MiB.
- [x] The memory arbiter replaces "one build at a time" (06/12): places held by the kernel, need measured per
      project and machine, jobs that fit, lowest priority, the youngest gives way under pressure. Measured on
      the PC: 4 projects at once (assay, banc, ctxroute-policies, forge), 12 jobs each, nobody waited, 8.7 s
      against 10.6 s one after the other; a 2.5 GB eater made a build give way in 1.2 s, then exit 0. Two
      designs measured and dropped: total jobs capped to the cores (10.7 s against 8.3) and a reservation of
      jobs x one job (assay reserved 6.3 GB, a 4th project waited for RAM nobody used). Windows counts the
      commit left too (no page file: 9.3 GB RAM but 6.3 GB commit left). Floors moved from the coquille's
      forge.conf to the PC's machine file (same values): a 3 GB floor starved the 2 GB bench VM forever.

## 00. ONE door for every framework (operator, 06/12/2026), FIRST
- [x] NO FRAMEWORK FIGHTS ANOTHER (operator 23/12: « is everything really well built in the whole ecosystem, does any
      framework conflict with another, above all on memory »): one audit of admit, forge, assay, stack, ctxroute,
      safe-growth, the bench and the local AI, each question answered by a measure and not by a doc: (a) every heavy
      launch goes through admit, on Windows and in WSL; (b) one ledger, one floor, one rank order, and every pinned
      admit revision reads the same ledger; (c) nothing is counted twice or by nobody (RAM drive, WSL page cache, VM);
      (d) no rule, timeout or budget written in two places that can disagree; (e) no lock taken in two orders. Done
      when each answer has its command and its output, and each conflict found is fixed with its guard.
      Read 23/12 (sources, nothing played): forge pins the published admit. The RAM drive's build directories have ONE
      evictor (its service calls `forge --evict-idle`). The local AI starts through admit; its own arbiter chooses
      between AIs only. To judge: the running `admit-sentinel` is a build of 20/12, 11 commits of `crates` behind the
      door (install it again, then a guard that names a stale one); the local AI can still remove the WHOLE RAM drive
      by its own rule, beside the door; the 3072 MB floor is written in forge's machine file AND in admit's default.
      (d) DONE 23/12: the memory kept for the human had two sources that disagreed (Linux: forge 256, admit up to 3072);
      `floor-ram-mb` left forge, admit's `floor-mb` is the one reserve (CONTRACT F18). (b) DONE 23/12: one ledger, one
      floor, one rank order, forge pins the published admit, the running sentinel is the published one.
      (c) DONE 23/12, measured with a build running: the door says 10,239 MB left, Windows 10,287 MB of commit; the two
      leases (WSL build zone 3,821 MB, RAM drive's build directories 2,362 MB) « may still take 0 MB »: held memory is
      only in the system's figure, a promise only in the ledger. (a) DONE 23/12, by the `heavy-door` gate of every house
      repository (admit, assay, the bench, forge, ctxroute, safe-growth and the shell's), no exception in force; the
      local AI by its own test. The hand-run scripts of the model server were a real hole: eight kept the program in a
      variable and the guard read only names written where they start; it follows the variable since 23/12 (assay,
      `a_heavy_program_kept_in_a_variable_is_red_where_it_starts`). (e) scripts: `assay
      locks` R4 refuses two orders, in every repository. Programs: a build takes forge's places THEN the door's machine
      lock, and the door takes no other lock and runs no command under its own (read, not played).
- [x] THE FRAME INTERPOLATOR OF THE LOCAL AI STARTS BESIDE THE DOOR (found 23/12 by the audit above; CLOSED 23/12: 1168 MB measured on a real clip, counted beside the video job, its own door test red on a sabotage): the video chain
      starts it while the next clip renders, and that render holds « whatever fits »: sent through the door as it is, it
      would wait for the very job it belongs to. Close: its memory measured once with a real clip, then counted in the
      video job's own need (or declared as part of it), and the local AI's door test names it.
- [x] (CLOSED 23/12, served by assay, never a second copy here: `assay start` plays the tests as a job that outlives its caller, `assay wait` blocks on its end and returns its code) DETACHED RUNS (operator 18/12: « no friction left »): `forge --detach <cargo args>` starts the command as a job of
      the machine (its own process group, output in the job's file, verdict written when it ends) and prints its id;
      `forge --wait <id>` blocks on the job's END (kernel, never a poll) and prints its verdict and the tail. Measured
      cause, 18/12: six `forge test` runs waited for memory behind a bench VM and were cut by their caller's 10 s
      limit, results lost, replayed by hand; a repository whose suite outlives the caller (admit, a remote dev server)
      could not be proven at all. Test: a detached run outlives its caller and `--wait` returns its exact code.
- [x] A CI JOB NO MACHINE EVER TOOK IS NOT A RED (23/12: assay, three publications blocked by a Mac GitHub never
      attributed, « not acquired by Runner », 0 step played): `stack publish` reads the failed jobs of a red run and lets
      through, said by name, a run whose only unfinished jobs have no runner and no step. Test: such a run, then the same
      with one step played (red).
- [x] (DONE 23/12: `forge --linux <cargo args>`, `forge --linux --install <binary> <folder>`, CONTRACT F32) LINUX BUILDS ARE A FORGE FEATURE, never a per-repository copy: `forge --linux <cargo args>` runs cargo through
      the machine's `linux` runner with a target in memory, and `--install <binary> <folder>` installs a Linux build into a
      Linux folder through the same runner. Measured cause, 18/12: `forge-linux.conf` + `tools/build-linux.sh` exist in
      two repositories already (copies), and `--install … /usr/local/bin` answered « no folder » because the forge seen
      from the Linux side is the Windows binary. Test: one Linux build and install from Windows, the per-repository
      runners removed.
Finish line: every program of ours runs its heavy work (builds, renders, local AI, VMs) through ONE memory
door, compiled into it (no daemon, nothing to install apart), and the door is the same everywhere.
Why: no page file means the commit limit is the RAM; the PC logged 7 « virtual memory exhausted » events on
06/12 (RAM drive 5.2-8.6 GB, WSL 6.2-9.4 GB, an agent 3.4 GB) and froze twice: each tool watched alone, nobody
added the maxima. Watching cannot prove anything (a build commits GBs between two looks); an addition can.
- [x] ONE COMMAND MOVES A PINNED DEPENDENCY THROUGH THE FLEET (20/12, paid: forge published twice on an older admit
      after a by-hand `rev` move; stale pins are now refused by `stack`, the by-hand chain is not gone): `stack release`
      publishes the dependency, writes its PUBLISHED commit into every dependent's manifest and lock (cargo itself,
      `cargo update -p <crate> --precise`), proves, publishes and installs each dependent, then checks every installed
      copy is the same binary; done when moving admit into forge is that one command and no step is typed by hand.
- [x] The door is `admit` (zenonlab/admit, its own repository, std only, CI Linux + macOS + Windows + a root
      Linux job proving the systemd ceiling): `admit::run` starts a job only if memory left covers every
      running job's ceiling + every reserved process + the job's ceiling + the floor, then the kernel holds it
      under that ceiling (Windows job object, Linux systemd scope, macOS declared). A library, not a program:
      "installed once, upgraded if older" is Cargo's pinned revision in each program (06/12).
- [x] forge starts every build through it (forge-os `start`): ceiling = forge_decide::ceiling (measured:
      what the arbiter reserved up to twice the measure; never measured: all the room), sized under the
      door's lock (`min_mb`); a build that fails AT its ceiling grows its need and starts again (seen red on a
      sabotage); a door refusal is exit 4 « REFUSED by the memory door » (tested). Cost: +47 KB, a no-op build
      0.19 s end to end (06/12).
- [ ] FINISH LINE (operator, 23/12): no out of memory from the Rust ecosystem, the hardware fully used, one common door;
      then the OS on 2, 4, 8 and 16 GB and several core counts, in VMs. Done when the lines below that name it are.
- [ ] NOT a priority (operator, 23/12; the Rust ecosystem first): the Node frameworks' heavy steps go through the door,
      with a guard red on a heavy launch outside it. The bench VM and the local AI already do.
- [ ] forge-os keeps its own job-object FFI (forge's kill-on-close job): move it into admit (one FFI).
- [x] (DONE 23/12: rebuilt from this tree and installed) WSL's `/usr/local/bin/stack` (Linux build) predates the first-publication fix (7920212): rebuild it
      in WSL (publication runs from Windows, so nothing uses the gap today).

## 0. Arbiter, still open (06/12)
- [x] (CLOSED BY CONSTRUCTION 23/12: a cargo started outside forge is refused by cargo itself, on Windows and in WSL, so every rustc of the machine belongs to a build forge counts; a build measured in a crowd stays provisional) A crowd forge does NOT see still becomes a need (12/12: ctxroute-policies, 1 job, asked 16 968 MB and was
      refused, with no `crowded` marker: `next_need` judged the build alone). Probable cause, not measured: the build
      ran beside an assay mutation bench whose builds forge did not count as neighbours. Remedy used by hand: the
      marker `%TEMP%\forge-need-ctxroute-policies_crowded`. Fix: count every compiler process of the machine (not
      only forge's own places) when judging « alone ». Test: a build measured beside a foreign `rustc` writes `crowded`.
- [x] A build with NOTHING to do still asks the memory door for its whole measured need (07/12 20:34 and 20:50: arch-config bench programme step, `build --bin coquille` already up to date from the rust step, asked 3 043 MB next to the bench VM, waited, cut at 120 s twice). Ask the door only for what cargo will really build: first `cargo build --message-format=json` freshness (or `-Z unstable-options --build-plan` if stable later), a fresh unit set = run without a reservation. Test: an up-to-date build passes with the door full.
- [x] A build waits SILENTLY at the memory door while HOLDING its forge place (07/12 16:22: `forge --conf arch-config/forge.conf
      build` printed « 9 job(s), beside 0 build(s) », then `admit::run(wait: true)` in `forge_os::start` waited behind
      the bench VM (priority 0, 2 600 MB) for 8 min with NO child process, 4 833 MB reserved: the bench's programme step
      waited for room and was cut at 120 s, an assay build waited too; same symptom as arch-config a-faire « no output
      for 600 s »). PART DONE 07/12 (18 min seen again): the door is asked without waiting first; refused ⇒ said
      (forge_decide::door_refused), make-room run while the door still refuses (stops an idle bench VM), then the wait.
      DONE 23/12 (F17): it reserves nothing, counts as no running build, and wakes who waited for it; its wait is off
      the budget. Tests `a_build_that_waits_at_the_door_wakes_the_others_and_counts_for_nothing`,
      `needs::an_unmeasured_build_never_waits_for_one_that_waits_at_the_door`.
- [x] (DONE in admit: memory given back outside the ledger is read every 2 s, declared time, no system signals it; test `memory_held_outside_the_door_is_waited_for_and_only_the_impossible_refused`) The memory door wakes a waiter only when a HOLDER ends (07/12 15:40: `forge test` waiting for 2 685 + 512 MB
      while the door had 3 358 MB, the bench VM its only holder, idle for 10 min). Done = a waiter re-decides when
      memory comes back by other means (Windows memory resource notification, Linux PSI trigger, never a timer),
      proven by a test where memory freed outside the ledger wakes it.
- [x] The door tests leave their slot notes and need files in the temp folder (`forge-Local_forge-door-<pid>-*`,
      `forge-need-forge-door-<pid>-*`: 9 + 3 seen on 07/12): done on 23/12: each test takes away its folder, its notes and its needs, and a test counts what is left.
- [x] The coquille on native Linux (06/12, 6 GB copy of the bench VM, desktop running, from empty): the SAME
      forge.conf, its runner compiler.sh, nothing overridden: code 0 in 191 s, zone 3 272 MiB in tmpfs, two
      give-ways under pressure (4 -> 2 -> 1 job, PSI 1.6 %), no cut.
- [x] Case 3 on native Linux (06/12, same machine): forge building on 1 job, nekora beside it, then an eater
      of available memory minus 180 MB: the youngest (nekora) gave way 6.3 s after the eater started, three
      times (6 -> 3 -> 1 job), then both ended with code 0 (nekora 16.9 s).
- [x] The RAM drive gone (Windows removed R: under memory exhaustion, 06/12 17:26): machine key `bring-drive`,
      run only while memory is above the floors, then the drive checked again (test red on a sabotage). On
      the PC, R: removed by hand then one `forge build`: brought back without admin rights, code 0 in 2.9 s.
- [x] Alone on 1 job, the coquille was cut on the VM at PSI full avg10 1.1 % with 1 399 MB left (182 s in):
      a cut now needs the reserve eaten or 60 % held 30 s (systemd-oomd's defaults, test red then green).
- [x] A never-measured build started with every core and froze the 2 GB VM before the first watch turn:
      it now starts on what the memory left allows at 1 GB a job (`UNMEASURED_JOB_MB`, test red then green).
- [x] Nekora through forge on native Linux (06/12, bench VM, its own forge.conf, nothing overridden):
      `forge build -p nekora-contrat -p nekora-consignes` exit 0 in 25 s, need measured 472 MB. Declared, not
      built there: the whole service (its tests take 5.5 GB, skill /nekora) does not fit a 2 GB machine; its
      Linux build is proven by its CI on the dev server (`npm run ci`), not through forge.
- [x] (2026-12-23, build seen on the server, every service kept its process) The whole Nekora through forge on a Linux machine that holds it: forge, its machine file and the cargo
      wrapper installed on the dev server (one command), then `outils/serveur-dev.sh` through forge.
- [x] A lone one-job build below the RAM reserve on Linux is left to the kernel (cut at PSI 60 % held 30 s;
      oom_score_adj 1000 aims the kernel's killer at the build): the 2 GB VM had thrown away 234 s at 217 MB.
- [x] Measured needs survive a reboot (Unix /var/tmp; Arch's /tmp is a tmpfs: every need was lost when the
      VM restarted, so every project built alone again on 1 GB a job).
- [x] The coquille on the 2 GB VM, declared: its build zone (3.2 GB measured) cannot live in that RAM, and a
      zone on a disk is refused by name (operator: builds never on an SSD; compiler.sh code 9 in 48 ms).
      Measured 06/12 evening with zram (zstd, 3.7x on the build zone, disk swap off): desktop on, the kernel
      killed the build alone at the Slint UI crate (one rustc 700 MB, oom_score_adj 1000, desktop untouched);
      desktop off, killed again at a 2.4 GB zone (zram full). 2 GB cannot build the coquille without a disk.
- [x] Watch faster than once a second on Linux: CLOSED, nothing to gain. The kernel refreshes the average forge
      judges (`full avg10`) every 2 s only (kernel/sched/psi.c, `PSI_FREQ`), so the 1 s turn already sees each
      value; a trigger would wake forge on a number that has not moved. admit's sentinel holds the PSI trigger.
- [x] Cores lent to a running build (CONTRACT F28): one that came back with 1 job, or started beside a VM, gets the
      cores the others leave, within the memory it already has.
- [x] The same through a WSL runner started from Windows (the coquille, `forge --linux`): the runner holds the tokens in
      its own fifo, told their number on its standard input.
- [x] The directories of `forge --linux` (`/dev/shm/<name>-linux`) are leased to the memory door, given back when a
      request waits (measured 2026-12-23: 1,063 MB of three projects held there, no lease; the door sees less room, never
      why).
- [x] (2026-12-23, `Hold::grow`) A loan stops at the ceiling the door gave: a build that gave way and came back small may stay short of memory for
      it. Needs the door to raise a running job's kernel limit (admit).
- [ ] A project names the door jobs its build NEEDS (`needs` key, passed as admit's `Request::needs`), so a build
      waiting for room never releases its own lease (2026-12-18: arch-config's build zone, a lease since that day,
      3,964 MB released for the very build that then refilled it). The pinned admit already has `needs` (read in
      its tree 2026-12-19). Test: a waiting build leaves a lease it names.
      2026-12-19, measured, the cost: the same give-back at 23:56, the zone refilled to 4,412 MB at 23:57 with
      NO lease left (the lease unit had ended), then that build waited at the door 3 h (4 s of CPU) for the room
      its own refilled zone took; the bench pass behind it never ended. Done also when a zone refilled for a
      build is a lease again before that build asks the door.
- [x] A build waiting AT THE DOOR (admitted by the arbiter, refused by admit) kept its place and its whole
      reservation (`this build's place stays held`): 2026-12-19 an assay build needing 252 MB a job waited
      45 min behind a coquille build reserving 5,544 MB that never started cargo. A place held only waits for the
      door must not count as running for other builds that fit; test: a second small build starts while the
      first waits at the door.

## 1. Prove what is not proven yet (each a test that goes red)
- [ ] F8 ceiling: a build over `ceiling-mb` exits 5 (door test with a tiny ceiling and a real tiny crate).
- [ ] F9 cache: restore into an empty target, rewrite only on a fingerprint change (door test).
- [ ] Cut during a build (7) and "a give-back turn never cuts": needs a floor crossed mid-build (fake
      reading through FORGE_* or a pure watch-step function in forge-decide, then tested).
- [x] macOS: the public CI (.github/workflows/test.yml) runs every test on Linux, macOS and Windows: green (06/12, run 47647893088).
- [x] (15/12, done) `--install` folder written the Git Bash way (a drive written as `/c/...`, what `dirname` of `which` gives under Git Bash) answers "no folder" on Windows (15/12): accept it (the OS module turns `/x/` into the drive X), test seen red first.

## 2. Move the remaining projects (one commit each, its own proof: a real build + its guards)
- [x] arch-config coquille (06/12): forge gained `runner`, `make-room` and the lock handed down
      (FORGE_LOCK_HELD, carried by WSLENV; WSL's cargo wrapper believes it only while the mutex is really
      held). forge.conf at the repository root runs `wsl ... sh outils/compiler.sh` (compiler.sh stays the
      inner door, identical on the native OS); compiler.ps1 only relays. Guards 64 and 99 rewritten to judge
      forge.conf, every sabotage seen red; 12, 23, 78, 84, 88 judge compiler.sh and stay green. Proof:
      build --tests 4 s, test 32 binaries 7 s, the bench path from WSL 3.7 s, verifier.sh 112 green.
      Measured first: killing wsl.exe ends the whole Linux tree, so no extra stop command is needed.
- [x] nekora (06/12, 830d001): compiler-en-ram.ps1 builds through forge (FORGE_<KEY> per program from
      chantiers.json) and keeps only the delivery (weight, idle memory, voice); its D: copies migrated.
      Guard les_plafonds_de_chantier_ne_montent_pas kept.
- [x] Unify the exit codes of the coquille (06/12, by the move): refused 4, ceiling 5, budget 6, cut 7 are
      forge's table (compiler.sh's own zone ceiling was already 5); 8 mold, 9 zone, 10 counters stay its
      own, no clash. Callers (the bench) only test non-zero.
- [x] Lock holder and cargo wrapper versioned (06/12): `forge --hold-lock` (F13) replaces the PowerShell
      holder; tools/cargo-lock.sh (Linux and WSL, one script) replaces the unversioned installer. MEASURED
      first: the old design held the Windows lock through a coprocess whose pipe bash closes on exec, so the
      lock was FREE while cargo ran; named pipes opened as files survive exec (proof: held while cargo runs,
      freed 86 ms after kill -9, shared root/user; red when the pipe is closed early). Time per wrapped cargo:
      240 ms (PowerShell holder) -> 108 ms -> 44 ms (forge's place measured at install, not searched on the
      Windows PATH each call: 70 ms). CI job `cargo-lock` proves it on native Linux.
- [x] Native Linux (06/12): machine key `linux` (F14, `none` = directly) and `{linux}` in project values, so
      arch-config's ONE forge.conf builds under Windows (`wsl -d archlinux -u root --`) and on the OS. Proof:
      Windows 3.9 s; WSL with a native machine file 3.0 s; the bench VM (real Arch, user, forge installed by
      arch-config/outils/poser-forge.sh: forge + stack + machine file + cargo wrapper, 22 ms per cargo) built
      a coquille crate through the same forge.conf, code 0. Found and fixed there: the user could not mount the
      build zone (fstab line at install now) nor remount it each call, and mold was missing from the OS list.
      CI warnings are refusals on every system (`-D warnings`: an unused_mut seen only on Linux).
- [x] (2026-12-23) Nekora's dev server (`outils/serveur-dev.sh`) still runs a bare cargo there: give it forge (one
      `forge-machine.conf` + `cargo install --git`) and call `forge` instead. Nekora itself builds through
      native Linux forge (nekora-consignes, 5.2 s, 06/12).

## 3. Guards (fail-closed, seen red on a sabotage)
- [x] Fleet guard (06/12): `stack fleet` checks every Rust repository under the folders given, in
      parallel (8 repositories, gates included, 1.5 s on Windows); typed exceptions (`protection`), dead
      ones red, nothing found red. Seen red: no exception file => 3 lines on the unequipped repository.
      Wired as a session-start hook of the operator's machine (`--hook`). Not yet seen through a real
      session start (a session launch exceeds the 10 s command ceiling): the next session shows it.
- [x] Speed, before => after (06/12, measured): machine lock per cargo 240 => 44 ms (WSL), 22 ms on native
      Linux; one coquille piece retouched and rebuilt through forge 4.1 (29/11) => 3.8 s, of which 2.4 s
      is a build with nothing changed (cargo 1.2 s of it); forge's own test suite under 1 s; fleet check
      1.5 s for 8 repositories (Windows), 4.1 s from WSL (drvfs reads).
- [x] Fleet guard on native Linux (06/12, bench VM): installed by arch-config/outils/poser-forge.sh (now forge +
      stack + assay: without assay every `stack check` and stack hook was red there), `stack fleet` green on
      an equipped repository (19 ms) and red on a bare Rust repository.
- [ ] assay's `identity` gate reads the account name as a personal word: on the bench VM (account `arch`) it
      flags forge's own tests (`wsl -d arch`), so every public repository is red for that account. Either
      a bench account that is not a common word, or `arch` declared generic in assay, with its test.
- [x] Under WSL the door is Windows' forge: `tools/cargo-lock.sh` now links `forge` to the `forge.exe` it
      measured (06/12: the fleet check found a Linux forge there without a machine file, every check
      refused). `cargo-lock-test.sh` is red on a stray forge (seen), green after the install.
- [ ] Windows looks for a program in the caller's own folder first: `stack.exe` run from the build
      folder starts the forge.exe built beside it, which has no machine file (seen 06/12). Installed
      side by side in one folder this is correct; a source-tree run should say which forge it used.
- [x] (2026-12-23, F27) A cargo build outside forge refused, by cargo itself instead of a hook that reads commands: a
      script, an editor or a person meets it too. msbuild/npm stay declared out of scope.
- [ ] Anti-copy: no compile-in-ram script left in any project.

## 4. Measured finish
- [ ] The 05/12 case replayed: R: at 9.8 GB with idle projects, a coquille build needing memory: idle
      ones evicted, the build NOT cut. Before/after numbers written here.
- [ ] SSD writes of a day of work measured before/after (gardien-ssd counters).
- [ ] `debug` at the evict root (a plain `cargo` run whose CARGO_TARGET_DIR is the evict root itself) is
      seen by forge as an idle project named `debug`: evictable, harmless; the user variable stays.

## 5. stack follow-ups
- [x] Every third-party library OPTIMISED in development, by construction for the whole fleet (operator 18/12:
      « fix the whole class at once »): `stack install` poses `[profile.dev.package."*"] opt-level = 3` (our crates
      stay a fast debug build; Bevy's documented setup), `stack check` is red without it (typed exception with its
      reason, dead = red). Measured cause, 18/12: the coquille's render tests (Slint software renderer + text
      layout unoptimised) overran 9 s. Test: `stack check` on a manifest without the line names it.
- [x] `stack install` poses `* text=auto eol=lf`, not only `.githooks/* text eol=lf`, and `stack check` is red without
      it (12/12: every commit printed LF->CRLF warnings; fixed by hand in safe-growth, ctxroute-policies, odoo-mcp,
      still missing here in forge). Test: `stack check` on a repository without the line names it.
- [x] forge public (operator's decision, 06/12): every gate, English commits, MIT; the hooks' install hint is
      `cargo install --git <URL> stack`; an older hook line is replaced in place, never doubled (test).
- [x] One publishing door (06/12): `stack publish` (tree only, publishing identity, gates on tree and
      message, token never in argv) publishes forge and assay; assay's publish.sh removed. ctxroute-rs never
      publishes main: its ci-probe.sh pushes probe branches (another contract, kept).
- [ ] Duplicate English commit checks: assay's and ctxroute-policies' own commit-msg lines run beside the
      stack's; keep one door (stack) once its detector is proven as strict on their corpora.
- [x] A fleet guard: every Rust repository under Desktop has a stack.conf and `stack check` green
      (`stack fleet`, at every session start).
- [ ] `stack publish` holds in the 10 s of a command when GitHub is slow (17/12: gates ~4 s, then `gh run list`
      5.2 s, then ls-remote + fetch + push; `git ls-remote` alone > 9 s, curl to github.com 9 s without an answer
      on the default route, 3.5 s forced IPv4; minutes later 0.16 s, no IPv6 route, published at once): the
      slowness was transient, so read the CI in parallel with the gates (the only gain in our hands). Test: a
      slow fake `gh` does not add to the gates' time.

## 6. Park follow-ups (F6e, 2026-12-20)
- A `.forge-part` left in the park by a park killed mid-copy is never deleted while its project stays parked:
  the park listing skips it. Delete leftovers in `sync_tree` (the plan sees them as absent from the source).
- Linux cross-user ownership (root evictor, user's build) proven only by reading: run the root timer once
  on a native machine and see the user's build restore and rewrite its park.

## Known, not proven (outside this finish line)
- C++ builds (neurocore compiler.ps1, MSVC code page, sd.cpp, llama.cpp): same door later, not forge v1.
- Seen once (06/12, native Arch proof machine): a one-piece touch recompiled 22 crates (i18n, xdg, leaf
  crates) after builds cut mid-way from another launch context (ssh vs systemd-run). Not reproduced to date:
  the same switch then rebuilt only the 8 crates that depend on the piece (2.4 s). Next sighting: run with
  CARGO_LOG=cargo::core::compiler::fingerprint=info and read the reason before anything else.

## Inventory of the scripts replaced (06/12, read from the sources; each line = a capability forge MUST keep)
### Common (written N times today, ONE clause each in forge)
- Machine lock `Local\nekora-compiler-en-ram`, no wait, abandoned mutex accepted; coquille gets it from
  WSL's `/usr/bin/cargo` wrapper (not read yet: read it before moving the coquille).
- TEMP/TMP (TMPDIR) on the RAM disk; build dir must be on R: else refused; R: folders recreated after a wipe.
- Floors before start AND watched while building: R: free, free RAM, commit left (coquille 2048/3072/3072 MB;
  nekora RAM = watched-RAM threshold `IA_LOCALE_SEUIL_DISQUE_RAM_MIO` > ia-locale.json > 4096, + margin 1024,
  R: 3072). Floors may only be raised by a caller, never lowered.
- Watchdog (1.5 to 2 s): give memory back first, never cut on the give-back turn, then cut ONLY its own
  build tree (today 4 different kill scopes: own tree / own PID or target / pkill all of WSL / machine-wide).
- Time budget per program (wrappers 40 s; nekora min(40, `zero_max_s`), from-scratch build still delivered).
- Library cache on D:, restored only when the zone is empty (timed), rewritten only when its fingerprint
  changes (third-party lock blocks, dependency/profile lines, `rustc -vV`, RUSTFLAGS, comments ignored),
  temp file then rename; `incremental` never in the cache.
- Ceiling per program that only goes down (coquille `plafond_mio` 6144; nekora `plafonds_mio` per program,
  over ceiling = refused AND the build dir deleted, nothing delivered).
- Eviction: stale versions of our own crates after EVERY build (one find/awk pass, 0.12 s); crate-graph
  hash change = our products removed before cargo, third parties kept; other programs' dirs evicted oldest
  first, freed space counted (never re-read from the disk); `incremental` dropped when space is short.
- Process handle read (PowerShell 5.1 empty exit code); summary line per build in a journal.
### Exit codes today (CLASH: forge fixes ONE table)
- wrappers/nekora: 4 refused, 6 over time, 5 over ceiling/refused, 1 cargo failure or cut.
- coquille: 6 refused at the floors, 7 cut (only a `CUT:` line), 5 ceiling, 8 mold missing, 9 zone mount,
  10 coverage zone, 2 unknown chantier command; otherwise cargo's own.
### Per-project plug-ins (options of forge.conf, never forge code)
- coquille: WSL relay; ext4 image on R: in loop, direct I/O, `noatime`, `lazy_itable_init=0`, SPARSE flag
  (fsutil) before sizing, rebuilt when allocation exceeds use by 2048 MB, orphan loop devices detached, ghost
  zone remounted, smaller ceiling = smaller zone, zone under /run (one mount across namespaces), tmpfs on the
  Linux OS; mold (code 8 missing); coverage `RUSTC_WRAPPER` (coquille crates only, `_ui` crates without
  counters) + coverage zone cleaned when the wrapper fingerprint changes; `LLVM_PROFILE_FILE` in the zone;
  WSL `drop_caches` + `compact_memory` before start and in the watchdog; bench VM stopped when idle, queue
  asked to yield the VM, VM given back once; `-Paquet` (paquet.sh); dead RAM-disk mount remounted; read-only
  commands for guard 12 (`taille`, `graphe-empreinte`, `inc-a-jeter`, `a-jeter`, `membres`, `entree-empreinte`).
- nekora: program list and `chantiers.json` (size, weight, idle memory, library count, zero-time ceilings);
  `-net` profiles (`sans_rattrapage`); `+publie` dirs; `CARGO_INCREMENTAL=0` for `SansRestes`/`Publie`;
  `-Carte` (/MAP), `-Temps` (--timings); voice libraries placed beside nekora.exe; idle-memory test of the
  built service; delivery copy of .exe/.dll; registry of build dirs with an alert when one vanished;
  `-Vider`, `-PeserApresCoupe`; library cache by robocopy /MIR with dates kept.
- mur-agent (isolated agent): CARGO_HOME on R:, offline, `CARGO_BUILD_JOBS` following free RAM (2..CPU),
  debug 0, incremental off, cargo registry copied to R:; `arreter-compilations.ps1` = machine-wide kill
  (stays an EMERGENCY tool outside forge, declared).
### Guards that judge these behaviours today (to rewrite against forge)
- arch-config 12 (chantier), 23 (coverage), 64 (single door, give-back, no cut on the give turn, code 7 only
  from CUT:), 78 (`$programme_vm` features), 84 (zone under /run), 88 (orphan loops), 99 (cache emptying).
- nekora: `les_plafonds_de_chantier_ne_montent_pas`.
- hooks: `garde-compilation-c(-core).js` (Node): output dir judged from cmake/ninja/--target-dir/
  CARGO_TARGET_DIR, bare cargo resolved by `cargo metadata`, junctions resolved, allowed list from
  the SSD guard's list of RAM disks, a WSL drive mount judged as its Windows drive, a Linux RAM folder passes. To port to Rust.
### SSD writes today (to keep at this level or lower)
- the coquille's library archive (tar.zst) and Nekora's library folder per program (<= its ceiling, 40-600 MiB,
  1900 release): only on a fingerprint change. Nothing else written to C:, D:, E: by these scripts.

## stack publish
- [ ] stack publish can run past the 10 s command rule (2026-12-20: CI read + gates + push on one call, no timeout allowed in front). Done when publish returns within 10 s and its slow part (CI wait, push) ends in a background job the caller waits for by its event.
- [x] Two builds started together: the second gave up at 600 s (wait-limit-s) instead of starting once the first ended (2026-12-20). Done when a test starts two builds of the same project together and the second starts as soon as the first exits, never at the limit.
- [x] (2026-12-23, F26: `assay proven`) stack publish refuses a tree whose changed crates were never played green on it (2026-12-21: assay published twice with assay-locks tests red; the mutation proof was there, the unmutated tests of the change were not, the public CI saw it). Done when publish asks `assay result <step> <test> --tree <tree>` for every test the change selects and refuses any not green, with its test in stack-plan.

- [x] (2026-12-23) Split every code file above 800 lines: the last one, stack-plan/lib.rs, gave its publication decisions to publish.rs.
- [x] (2026-12-23, F11b and F23: a lease named by `needs` and gone = the full need, and the size its restore was SEEN to take in the floor; tests `needs::a_zone_to_read_back_weighs_in_the_first_ceiling_asked`, `needs::a_build_whose_needed_lease_is_gone_asks_the_full_need_at_once`; the very first restore of a project still costs one turn, which measures it) A build waiting at the door makes its OWN build zone be given back, then must restore it under a ceiling that never counted it (measured 2026-12-23, coquille: 939 MB free, 1 172 needed; zone of 3.6 GB dropped, two restores killed or waited, 1 job at the end). Giving it back wins nothing: what it frees is what the restore takes. Done when a build whose own lease (`needs`) was given back asks the door for its zone as well, and a test shows no turn lost to a killed restore.

## A runner that must first reload its RAM disk (measured 2026-12-23, CLOSED the same day by F11b and F23: see the line above)
After the project's build zone was given back, the next build asks the need of a warm zone (1,662 MB); the runner
then reloads 3.8 GB under that ceiling, is killed (code 12), and forge starts again with a grown need: one wasted
turn (about 7 s) and one job instead of several. Done when the runner says the size it is about to reload BEFORE it
writes (known from its copy), and forge asks the door for it at the first turn.
- [ ] JOB TOKENS LOST AFTER A WAIT FOR CORES (2027-01-01, native Linux): « waiting for cores », then cargo says « failed to connect to jobserver …/forge-jobs: no such file »; the build goes on with cargo's own count, the cores lent are lost. Find who removes the pipe's name between the wait and the start.
