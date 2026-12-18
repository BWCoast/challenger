--------------------------- MODULE BonnevilleCrash ---------------------------
(*
 * Formal TLA+ crash-consistency and concurrent compaction/reseed model of
 * Challenger Bonneville flat-state storage
 * (`xrpl-bonneville/src/journal.rs`, `recover.rs`, `checkpoint.rs`,
 *  `compact.rs`, `store.rs`).
 *
 * Models:
 *   1. Write-ahead ledger commit sequence:
 *      WriteObjectLog -> BeginJournalWrite -> FinishJournalWrite -> FsyncJournal.
 *   2. Concurrent three-phase off-lock compaction commit:
 *      - Phase 1 (`PrepareCompactionCommit`, on-lock): snapshots CoW arena at
 *        `(compactionGen, epoch)`, sets `compaction_commit_in_flight = TRUE`.
 *      - Phase 2 (`WriteCompactTmp`, off-lock): writes `checkpoint.tmp`
 *        (`CHECKPOINT_TMP`, compaction temp file) concurrently with foreground
 *        operations (`ReseedBulkLoad`, ledger commits).
 *      - Phase 3 (`FinalizeCompactionCommit`, on-lock): verifies
 *        `pendingGen = compactionGen`; only then atomically renames
 *        `checkpoint.tmp -> checkpoint.bin` and bumps `compactionGen`.
 *        Stale generations remove `checkpoint.tmp` and leave `checkpoint.bin`
 *        untouched, then release `compaction_commit_in_flight`.
 *   3. Foreground state checkpoint (`BeginStateCheckpoint` -> `FinishStateCheckpoint`):
 *      - Guarded by `~compaction_commit_in_flight`.
 *      - Uses generation-scoped `checkpoint.state.<compactionGen>.tmp`
 *        (`state_checkpoint_tmp_name`), completely disjoint from `checkpoint.tmp`.
 *   4. Foreground `reseed_bulk_load` (`ReseedBulkLoad`):
 *      - Calls `reset_empty()` (bumps `compactionGen`, removes `checkpoint.bin`
 *        and `checkpoint.state.<gen>.tmp`, resets ledger base to new `epoch`)
 *        even while off-lock compaction Phase 2 is in flight.
 *   5. Crash & recovery (`CrashAndRecover`) at ANY point.
 *
 * Safety Properties Verified by TLC:
 *   - DurableMatchesCommitted: `fsyncedLen = committedSeq` always holds.
 *   - NoTornCommit: Recovered sequence never exceeds committed sequence.
 *   - CheckpointIntegrity: Whenever `checkpoint.bin` exists, it is intact,
 *     belongs to the current reseed `epoch`, and never exceeds `committedSeq`.
 *   - CompactionGuardMutualExclusion: `compaction_commit_in_flight` prevents
 *     concurrent foreground `checkpoint_with` writes (`checkpoint.state.<gen>.tmp`)
 *     from racing with off-lock compaction commit.
 *   - StaleCompactionNeverOverwritesCheckpoint: A stale pre-reseed compaction
 *     commit always fails the `pendingGen = compactionGen` check.
 *)
EXTENDS Naturals, Sequences

CONSTANTS
    MaxSeq,     \* Maximum ledger sequence per epoch (e.g., 3)
    MaxEpoch,   \* Maximum reseed_bulk_load epochs (e.g., 1)
    MaxGen      \* Maximum compaction_gen counter (e.g., 3)

ASSUME
    /\ MaxSeq \in Nat /\ MaxSeq >= 2
    /\ MaxEpoch \in Nat /\ MaxEpoch >= 1
    /\ MaxGen \in Nat /\ MaxGen >= MaxEpoch + 1

CompactPhases == {"Idle", "Prepared", "TmpWritten"}
StateCkptPhases == {"Idle", "WritingTmp"}

VARIABLES
    committedSeq,       \* Highest durably committed ledger sequence in current epoch
    logWrittenSeq,      \* Highest sequence whose object records are in the object log
    journalLen,         \* Number of entries appended to journal.log (may be un-fsynced)
    fsyncedLen,         \* Number of durably fsynced entries in journal.log
    tornTail,           \* TRUE if a crash occurred mid-entry write (invalid CRC tail)
    recoveredSeq,       \* Last recovered sequence after a crash (0 if not yet crashed)
    epoch,              \* Current reseed_bulk_load epoch
    compactionGen,      \* Monotonic FlatState.compaction_gen
    compactionInFlight, \* AtomicBool FlatState.compaction_commit_in_flight
    compactPhase,       \* Phase of off-lock compaction commit
    pendingGen,         \* Generation captured in PendingCompactionCommit
    pendingEpoch,       \* Epoch captured in PendingCompactionCommit
    pendingSeq,         \* Ledger seq captured in PendingCompactionCommit
    compactTmpValid,    \* TRUE iff checkpoint.tmp holds complete compaction bytes
    compactTmpEpoch,    \* Epoch whose data was written into checkpoint.tmp
    stateCkptPhase,     \* Phase of foreground checkpoint_with()
    stateCkptGen,       \* compactionGen used for checkpoint.state.<gen>.tmp
    stateCkptEpoch,     \* Epoch captured by checkpoint_with()
    stateCkptSeq,       \* Ledger seq captured by checkpoint_with()
    stateTmpActive,     \* TRUE iff checkpoint.state.<stateCkptGen>.tmp is on disk
    ckptBinExists,      \* TRUE iff checkpoint.bin exists on disk
    ckptBinEpoch,       \* Epoch of current checkpoint.bin
    ckptBinSeq,         \* Ledger seq of current checkpoint.bin
    ckptBinIntact       \* TRUE iff checkpoint.bin is uncorrupted

vars == <<
    committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
    epoch, compactionGen, compactionInFlight, compactPhase, pendingGen, pendingEpoch,
    pendingSeq, compactTmpValid, compactTmpEpoch, stateCkptPhase, stateCkptGen,
    stateCkptEpoch, stateCkptSeq, stateTmpActive, ckptBinExists, ckptBinEpoch,
    ckptBinSeq, ckptBinIntact
>>

TypeOK ==
    /\ committedSeq \in 0..MaxSeq
    /\ logWrittenSeq \in 0..MaxSeq
    /\ journalLen \in 0..MaxSeq
    /\ fsyncedLen \in 0..MaxSeq
    /\ tornTail \in BOOLEAN
    /\ recoveredSeq \in 0..MaxSeq
    /\ epoch \in 0..MaxEpoch
    /\ compactionGen \in 0..MaxGen
    /\ compactionInFlight \in BOOLEAN
    /\ compactPhase \in CompactPhases
    /\ pendingGen \in 0..MaxGen
    /\ pendingEpoch \in 0..MaxEpoch
    /\ pendingSeq \in 0..MaxSeq
    /\ compactTmpValid \in BOOLEAN
    /\ compactTmpEpoch \in 0..MaxEpoch
    /\ stateCkptPhase \in StateCkptPhases
    /\ stateCkptGen \in 0..MaxGen
    /\ stateCkptEpoch \in 0..MaxEpoch
    /\ stateCkptSeq \in 0..MaxSeq
    /\ stateTmpActive \in BOOLEAN
    /\ ckptBinExists \in BOOLEAN
    /\ ckptBinEpoch \in 0..MaxEpoch
    /\ ckptBinSeq \in 0..MaxSeq
    /\ ckptBinIntact \in BOOLEAN

Init ==
    /\ committedSeq = 0
    /\ logWrittenSeq = 0
    /\ journalLen = 0
    /\ fsyncedLen = 0
    /\ tornTail = FALSE
    /\ recoveredSeq = 0
    /\ epoch = 0
    /\ compactionGen = 0
    /\ compactionInFlight = FALSE
    /\ compactPhase = "Idle"
    /\ pendingGen = 0
    /\ pendingEpoch = 0
    /\ pendingSeq = 0
    /\ compactTmpValid = FALSE
    /\ compactTmpEpoch = 0
    /\ stateCkptPhase = "Idle"
    /\ stateCkptGen = 0
    /\ stateCkptEpoch = 0
    /\ stateCkptSeq = 0
    /\ stateTmpActive = FALSE
    /\ ckptBinExists = FALSE
    /\ ckptBinEpoch = 0
    /\ ckptBinSeq = 0
    /\ ckptBinIntact = TRUE

\* Step 1: Write object records for next ledger into append-only object log.
WriteObjectLog ==
    /\ logWrittenSeq = committedSeq
    /\ logWrittenSeq < MaxSeq
    /\ ~tornTail
    /\ stateCkptPhase = "Idle"
    /\ logWrittenSeq' = logWrittenSeq + 1
    /\ UNCHANGED <<
           committedSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
           epoch, compactionGen, compactionInFlight, compactPhase, pendingGen, pendingEpoch,
           pendingSeq, compactTmpValid, compactTmpEpoch, stateCkptPhase, stateCkptGen,
           stateCkptEpoch, stateCkptSeq, stateTmpActive, ckptBinExists, ckptBinEpoch,
           ckptBinSeq, ckptBinIntact
       >>

\* Step 2a: Begin writing journal entry (torn tail before full write + CRC).
BeginJournalWrite ==
    /\ logWrittenSeq = committedSeq + 1
    /\ journalLen = committedSeq
    /\ ~tornTail
    /\ stateCkptPhase = "Idle"
    /\ tornTail' = TRUE
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, journalLen, fsyncedLen, recoveredSeq,
           epoch, compactionGen, compactionInFlight, compactPhase, pendingGen, pendingEpoch,
           pendingSeq, compactTmpValid, compactTmpEpoch, stateCkptPhase, stateCkptGen,
           stateCkptEpoch, stateCkptSeq, stateTmpActive, ckptBinExists, ckptBinEpoch,
           ckptBinSeq, ckptBinIntact
       >>

\* Step 2b: Complete writing journal entry with valid CRC (still in OS page cache).
FinishJournalWrite ==
    /\ tornTail
    /\ journalLen = committedSeq
    /\ logWrittenSeq = committedSeq + 1
    /\ stateCkptPhase = "Idle"
    /\ tornTail' = FALSE
    /\ journalLen' = journalLen + 1
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, fsyncedLen, recoveredSeq,
           epoch, compactionGen, compactionInFlight, compactPhase, pendingGen, pendingEpoch,
           pendingSeq, compactTmpValid, compactTmpEpoch, stateCkptPhase, stateCkptGen,
           stateCkptEpoch, stateCkptSeq, stateTmpActive, ckptBinExists, ckptBinEpoch,
           ckptBinSeq, ckptBinIntact
       >>

\* Step 3: Fsync journal.log — ledger commit is now durable.
FsyncJournal ==
    /\ journalLen = committedSeq + 1
    /\ fsyncedLen = committedSeq
    /\ ~tornTail
    /\ stateCkptPhase = "Idle"
    /\ fsyncedLen' = journalLen
    /\ committedSeq' = journalLen
    /\ UNCHANGED <<
           logWrittenSeq, journalLen, tornTail, recoveredSeq,
           epoch, compactionGen, compactionInFlight, compactPhase, pendingGen, pendingEpoch,
           pendingSeq, compactTmpValid, compactTmpEpoch, stateCkptPhase, stateCkptGen,
           stateCkptEpoch, stateCkptSeq, stateTmpActive, ckptBinExists, ckptBinEpoch,
           ckptBinSeq, ckptBinIntact
       >>

\* Foreground state checkpoint step 1 (FlatState::checkpoint_with):
\* Rejected whenever `compactionInFlight` is TRUE; writes `checkpoint.state.<gen>.tmp`.
BeginStateCheckpoint ==
    /\ committedSeq >= 1
    /\ ~compactionInFlight
    /\ stateCkptPhase = "Idle"
    /\ ~tornTail
    /\ stateCkptPhase' = "WritingTmp"
    /\ stateCkptGen' = compactionGen
    /\ stateCkptEpoch' = epoch
    /\ stateCkptSeq' = committedSeq
    /\ stateTmpActive' = TRUE
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
           epoch, compactionGen, compactionInFlight, compactPhase, pendingGen, pendingEpoch,
           pendingSeq, compactTmpValid, compactTmpEpoch, ckptBinExists, ckptBinEpoch,
           ckptBinSeq, ckptBinIntact
       >>

\* Foreground state checkpoint step 2: atomically renames `checkpoint.state.<gen>.tmp` -> `checkpoint.bin`.
FinishStateCheckpoint ==
    /\ stateCkptPhase = "WritingTmp"
    /\ stateCkptPhase' = "Idle"
    /\ stateTmpActive' = FALSE
    /\ ckptBinExists' = TRUE
    /\ ckptBinEpoch' = stateCkptEpoch
    /\ ckptBinSeq' = stateCkptSeq
    /\ ckptBinIntact' = stateTmpActive
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
           epoch, compactionGen, compactionInFlight, compactPhase, pendingGen, pendingEpoch,
           pendingSeq, compactTmpValid, compactTmpEpoch, stateCkptGen,
           stateCkptEpoch, stateCkptSeq
       >>

\* Compaction Phase 1 (prepare_compaction_commit, on-lock):
\* Guarded by ~compactionInFlight; sets compaction_commit_in_flight = TRUE.
PrepareCompactionCommit ==
    /\ committedSeq >= 1
    /\ compactionGen < MaxGen
    /\ compactPhase = "Idle"
    /\ ~compactionInFlight
    /\ stateCkptPhase = "Idle"
    /\ compactionInFlight' = TRUE
    /\ compactPhase' = "Prepared"
    /\ pendingGen' = compactionGen
    /\ pendingEpoch' = epoch
    /\ pendingSeq' = committedSeq
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
           epoch, compactionGen, compactTmpValid, compactTmpEpoch, stateCkptPhase,
           stateCkptGen, stateCkptEpoch, stateCkptSeq, stateTmpActive, ckptBinExists,
           ckptBinEpoch, ckptBinSeq, ckptBinIntact
       >>

\* Compaction Phase 2 (PendingCompactionCommit::write_checkpoint_tmp, completely OFF-LOCK):
\* Can interleave concurrently with ReseedBulkLoad or foreground state changes;
\* writes ONLY to `checkpoint.tmp`, never to `checkpoint.state.<gen>.tmp`.
WriteCompactTmp ==
    /\ compactPhase = "Prepared"
    /\ compactPhase' = "TmpWritten"
    /\ compactTmpValid' = TRUE
    /\ compactTmpEpoch' = pendingEpoch
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
           epoch, compactionGen, compactionInFlight, pendingGen, pendingEpoch, pendingSeq,
           stateCkptPhase, stateCkptGen, stateCkptEpoch, stateCkptSeq, stateTmpActive,
           ckptBinExists, ckptBinEpoch, ckptBinSeq, ckptBinIntact
       >>

\* Compaction Phase 3 (finalize_compaction_commit, on-lock):
\* If pendingGen = compactionGen, atomically installs `checkpoint.tmp -> checkpoint.bin`.
\* If stale (pendingGen # compactionGen, e.g. after ReseedBulkLoad), removes `checkpoint.tmp`
\* WITHOUT touching `checkpoint.bin` and clears `compaction_commit_in_flight`.
FinalizeCompactionCommit ==
    /\ compactPhase = "TmpWritten"
    /\ stateCkptPhase = "Idle"
    /\ compactPhase' = "Idle"
    /\ compactionInFlight' = FALSE
    /\ compactTmpValid' = FALSE
    /\ IF pendingGen = compactionGen
       THEN /\ ckptBinExists' = TRUE
            /\ ckptBinEpoch' = compactTmpEpoch
            /\ ckptBinSeq' = pendingSeq
            /\ ckptBinIntact' = compactTmpValid
            /\ compactionGen' = compactionGen + 1
       ELSE /\ UNCHANGED <<ckptBinExists, ckptBinEpoch, ckptBinSeq, ckptBinIntact, compactionGen>>
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
           epoch, pendingGen, pendingEpoch, pendingSeq, compactTmpEpoch, stateCkptPhase,
           stateCkptGen, stateCkptEpoch, stateCkptSeq, stateTmpActive
       >>

\* Early drop/cancellation of PendingCompactionCommit clears compaction_commit_in_flight.
DropPendingCompaction ==
    /\ compactPhase \in {"Prepared", "TmpWritten"}
    /\ compactPhase' = "Idle"
    /\ compactionInFlight' = FALSE
    /\ UNCHANGED <<
           committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq,
           epoch, compactionGen, pendingGen, pendingEpoch, pendingSeq, compactTmpValid,
           compactTmpEpoch, stateCkptPhase, stateCkptGen, stateCkptEpoch, stateCkptSeq,
           stateTmpActive, ckptBinExists, ckptBinEpoch, ckptBinSeq, ckptBinIntact
       >>

\* Foreground reseed_bulk_load (reset_empty + bulk_load, on-lock):
\* May run while an off-lock compaction commit is in flight!
\* Bumps compactionGen, clears old checkpoint.bin & checkpoint.state.<new_gen>.tmp,
\* and starts a fresh epoch at committedSeq = 1.
ReseedBulkLoad ==
    /\ epoch < MaxEpoch
    /\ compactionGen < MaxGen
    /\ stateCkptPhase = "Idle"
    /\ epoch' = epoch + 1
    /\ compactionGen' = compactionGen + 1
    /\ committedSeq' = 1
    /\ logWrittenSeq' = 1
    /\ journalLen' = 1
    /\ fsyncedLen' = 1
    /\ tornTail' = FALSE
    /\ recoveredSeq' = 0
    /\ ckptBinExists' = FALSE
    /\ ckptBinEpoch' = epoch + 1
    /\ ckptBinSeq' = 0
    /\ ckptBinIntact' = TRUE
    /\ stateTmpActive' = FALSE
    /\ UNCHANGED <<
           compactionInFlight, compactPhase, pendingGen, pendingEpoch, pendingSeq,
           compactTmpValid, compactTmpEpoch, stateCkptPhase, stateCkptGen,
           stateCkptEpoch, stateCkptSeq
       >>

\* Crash at ANY step: drops un-fsynced journal tail, torn journal entry, and volatile
\* in-flight compaction/checkpoint handles; atomic `checkpoint.bin` remains intact.
CrashAndRecover ==
    /\ recoveredSeq' = fsyncedLen
    /\ journalLen' = fsyncedLen
    /\ logWrittenSeq' = fsyncedLen
    /\ tornTail' = FALSE
    /\ compactionInFlight' = FALSE
    /\ compactPhase' = "Idle"
    /\ compactTmpValid' = IF compactPhase = "Prepared" THEN FALSE ELSE compactTmpValid
    /\ stateCkptPhase' = "Idle"
    /\ stateTmpActive' = FALSE
    /\ UNCHANGED <<
           committedSeq, fsyncedLen, epoch, compactionGen, pendingGen, pendingEpoch,
           pendingSeq, compactTmpEpoch, stateCkptGen, stateCkptEpoch, stateCkptSeq,
           ckptBinExists, ckptBinEpoch, ckptBinSeq, ckptBinIntact
       >>

Next ==
    \/ WriteObjectLog
    \/ BeginJournalWrite
    \/ FinishJournalWrite
    \/ FsyncJournal
    \/ BeginStateCheckpoint
    \/ FinishStateCheckpoint
    \/ PrepareCompactionCommit
    \/ WriteCompactTmp
    \/ FinalizeCompactionCommit
    \/ DropPendingCompaction
    \/ ReseedBulkLoad
    \/ CrashAndRecover

Spec == Init /\ [][Next]_vars

\* SAFETY 1: Durable fsynced journal length ALWAYS equals committedSeq.
DurableMatchesCommitted ==
    fsyncedLen = committedSeq

\* SAFETY 2: After any crash & recovery, recoveredSeq never exceeds committedSeq.
NoTornCommit ==
    /\ recoveredSeq <= committedSeq
    /\ journalLen >= fsyncedLen
    /\ logWrittenSeq >= fsyncedLen

\* SAFETY 3: Whenever checkpoint.bin exists, it is uncorrupted, belongs to the
\* current reseed epoch (never overwritten by stale off-lock compaction), and
\* never describes an uncommitted ledger.
CheckpointIntegrity ==
    ckptBinExists =>
        /\ ckptBinIntact
        /\ ckptBinEpoch = epoch
        /\ ckptBinSeq <= committedSeq

\* SAFETY 4: `compaction_commit_in_flight` guarantees mutual exclusion between
\* in-flight compaction commit and foreground `checkpoint_with` writes.
CompactionGuardMutualExclusion ==
    /\ (compactPhase \in {"Prepared", "TmpWritten"}) => compactionInFlight
    /\ ~(compactionInFlight /\ stateCkptPhase = "WritingTmp")

\* SAFETY 5: A stale off-lock compaction from a prior epoch always fails the
\* generation check and never contaminates `checkpoint.bin`.
StaleCompactionNeverOverwritesCheckpoint ==
    ((compactPhase \in {"Prepared", "TmpWritten"}) /\ pendingEpoch # epoch) =>
        pendingGen < compactionGen

=============================================================================
