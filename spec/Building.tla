------------------------------- MODULE Building -------------------------------
\* counter-examples: BuildingUnlink BuildingTempFirst
\* anchored-by: crates/forge-os/src/trees.rs a_build_waiting_on_an_eviction_holds_the_marker_every_later_evictor_tries
\* covers: crates/forge-os/src/lib.rs crates/forge-os/src/places.rs crates/forge-os/src/trees.rs crates/forge/src/main.rs crates/forge/src/arbiter.rs crates/forge/src/evict.rs crates/forge/src/project.rs
(***************************************************************************)
(* A build directory is never emptied under a running build (CONTRACT     *)
(* F6b/F6c), checked over every interleaving of one build and two          *)
(* evictors (`forge --evict-idle`, a build's own eviction).                *)
(*                                                                         *)
(* A build locks the marker `<dir>/.forge-building` for its whole life; an *)
(* evictor empties a directory only while IT holds that marker's lock.     *)
(* A kernel file lock belongs to the FILE the path named when it was       *)
(* opened, not to the path.                                                *)
(*                                                                         *)
(* The races (found by this model, 2026-12-21):                            *)
(* - the evictor removed the marker after releasing it: the waiting build  *)
(*   locked the removed file, a second evictor created a NEW marker, locked *)
(*   it unopposed and emptied the running build's directory;               *)
(* - the build created its temporary folder BEFORE taking the lock: an     *)
(*   evictor holding it deleted that folder, the build then linked into a  *)
(*   folder that no longer existed.                                        *)
(* Today's rules: the marker is never removed (the directory stays, empty  *)
(* but for it); the build creates what it needs only once it holds it.     *)
(*                                                                         *)
(* Checked: Intact (no evictor deletes while the build holds the directory *)
(* or after it created anything in it) and Termination. Negative checks,   *)
(* each MUST fail: BuildingUnlink.cfg, BuildingTempFirst.cfg.              *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS Unlink,    \* TRUE = the old rule: an evictor removes the marker after releasing it
          TempFirst  \* TRUE = the old rule: the build creates its temporary folder before locking

Evictors == {"e1", "e2"}
Files == 1..3
None == "none"

VARIABLES cur,     \* the file the marker path names now (0 = none)
          nxt,     \* the next new file
          holder,  \* per file: who holds its lock
          bpc, bfile, made,  \* the build: its step, the file it opened, TRUE once it created content
          epc, efile,        \* per evictor
          broken   \* TRUE when an evictor deleted a running build's content

vars == <<cur, nxt, holder, bpc, bfile, made, epc, efile, broken>>

Init == /\ cur = 0 /\ nxt = 1 /\ holder = [f \in Files |-> None]
        /\ bpc = (IF TempFirst THEN "temp" ELSE "open") /\ bfile = 0 /\ made = FALSE
        /\ epc = [e \in Evictors |-> "open"] /\ efile = [e \in Evictors |-> 0] /\ broken = FALSE

(* Opening the marker by its path: the file it names, created when none. *)
Opened == IF cur = 0 THEN nxt ELSE cur
OpenEffect == /\ cur' = Opened /\ nxt' = IF cur = 0 THEN nxt + 1 ELSE nxt

(* --- the build --------------------------------------------------------- *)
BTemp == /\ bpc = "temp" /\ made' = TRUE /\ bpc' = "open"
         /\ UNCHANGED <<cur, nxt, holder, bfile, epc, efile, broken>>
BOpen == /\ bpc = "open" /\ OpenEffect /\ bfile' = Opened /\ bpc' = "lock"
         /\ UNCHANGED <<holder, made, epc, efile, broken>>
BLock == /\ bpc = "lock" /\ holder[bfile] = None
         /\ holder' = [holder EXCEPT ![bfile] = "build"] /\ bpc' = "build"
         /\ UNCHANGED <<cur, nxt, bfile, made, epc, efile, broken>>
BBuild == /\ bpc = "build" /\ made' = TRUE /\ bpc' = "end"
          /\ UNCHANGED <<cur, nxt, holder, bfile, epc, efile, broken>>
BEnd == /\ bpc = "end" /\ holder' = [holder EXCEPT ![bfile] = None] /\ made' = FALSE /\ bpc' = "done"
        /\ UNCHANGED <<cur, nxt, bfile, epc, efile, broken>>

(* --- an evictor -------------------------------------------------------- *)
EOpen(e) == /\ epc[e] = "open" /\ OpenEffect /\ efile' = [efile EXCEPT ![e] = Opened]
            /\ epc' = [epc EXCEPT ![e] = "try"]
            /\ UNCHANGED <<holder, bpc, bfile, made, broken>>
ETry(e) == /\ epc[e] = "try"
           /\ IF holder[efile[e]] = None
                THEN holder' = [holder EXCEPT ![efile[e]] = e] /\ epc' = [epc EXCEPT ![e] = "delete"]
                ELSE UNCHANGED holder /\ epc' = [epc EXCEPT ![e] = "done"]
           /\ UNCHANGED <<cur, nxt, bpc, bfile, made, efile, broken>>
EDelete(e) == /\ epc[e] = "delete"
              /\ broken' = (broken \/ made)
              /\ made' = FALSE
              /\ epc' = [epc EXCEPT ![e] = "release"]
              /\ UNCHANGED <<cur, nxt, holder, bpc, bfile, efile>>
ERelease(e) == /\ epc[e] = "release" /\ holder' = [holder EXCEPT ![efile[e]] = None]
               /\ epc' = [epc EXCEPT ![e] = IF Unlink THEN "unlink" ELSE "done"]
               /\ UNCHANGED <<cur, nxt, bpc, bfile, made, efile, broken>>
EUnlink(e) == /\ epc[e] = "unlink" /\ cur' = 0 /\ epc' = [epc EXCEPT ![e] = "done"]
              /\ UNCHANGED <<nxt, holder, bpc, bfile, made, efile, broken>>

Done == /\ bpc = "done" /\ \A e \in Evictors : epc[e] = "done" /\ UNCHANGED vars

Next == \/ BTemp \/ BOpen \/ BLock \/ BBuild \/ BEnd
        \/ \E e \in Evictors : EOpen(e) \/ ETry(e) \/ EDelete(e) \/ ERelease(e) \/ EUnlink(e)
        \/ Done

Spec == /\ Init /\ [][Next]_vars
        /\ WF_vars(BTemp \/ BOpen \/ BLock \/ BBuild \/ BEnd)
        /\ \A e \in Evictors : WF_vars(EOpen(e) \/ ETry(e) \/ EDelete(e) \/ ERelease(e) \/ EUnlink(e))

(* No evictor ever deletes what the build created. *)
Intact == ~broken

Termination == <>(bpc = "done" /\ \A e \in Evictors : epc[e] = "done")
=============================================================================
