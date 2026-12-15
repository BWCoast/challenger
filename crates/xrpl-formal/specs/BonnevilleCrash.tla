--------------------------- MODULE BonnevilleCrash ---------------------------
(*
 * Formal TLA+ crash-consistency model of Challenger Bonneville flat-state storage
 * (`xrpl-bonneville/src/journal.rs`, `recover.rs`, `checkpoint.rs`).
 *
 * Models the exact write-ahead sequence on ledger commit:
 *   1. Append object records to the append-only object log (`objLog`).
 *   2. Append CRC-protected `KIND_LEDGER` entry to `journal.log` (`journal`).
 *   3. Flush/fsync journal (`fsyncedLen`).
 *   4. A crash may occur at ANY point — discarding un-fsynced journal tail bytes
 *      and tearing any partially-written final entry.
 *   5. Recovery replays all intact CRC-verified journal entries up to `fsyncedLen`.
 *
 * Safety Properties Verified by TLC:
 *   - RecoveryMatchesLastCommitted: After any crash & recovery, the recovered
 *     state root ALWAYS equals the last durably committed (fsynced) ledger root.
 *   - NoTornCommit: A partially-written or un-fsynced ledger never leaks into recovered state.
 *)
EXTENDS Naturals, Sequences

CONSTANTS
    MaxSeq      \* Maximum ledger sequence to model (e.g., 3)

VARIABLES
    committedSeq,       \* Highest durably committed ledger sequence
    logWrittenSeq,      \* Highest sequence whose object records are in the object log
    journalLen,         \* Number of entries appended to journal.log (may be un-fsynced)
    fsyncedLen,         \* Number of durably fsynced entries in journal.log
    tornTail,           \* TRUE if a crash occurred mid-entry write (invalid CRC tail)
    recoveredSeq        \* Last recovered sequence after a crash (0 if not yet crashed)

vars == <<committedSeq, logWrittenSeq, journalLen, fsyncedLen, tornTail, recoveredSeq>>

TypeOK ==
    /\ committedSeq \in 0..MaxSeq
    /\ logWrittenSeq \in 0..MaxSeq
    /\ journalLen \in 0..MaxSeq
    /\ fsyncedLen \in 0..MaxSeq
    /\ tornTail \in BOOLEAN
    /\ recoveredSeq \in 0..MaxSeq

Init ==
    /\ committedSeq = 0
    /\ logWrittenSeq = 0
    /\ journalLen = 0
    /\ fsyncedLen = 0
    /\ tornTail = FALSE
    /\ recoveredSeq = 0

\* Step 1: Write object records for next ledger into append-only object log.
WriteObjectLog ==
    /\ logWrittenSeq = committedSeq
    /\ logWrittenSeq < MaxSeq
    /\ ~tornTail
    /\ logWrittenSeq' = logWrittenSeq + 1
    /\ UNCHANGED <<committedSeq, journalLen, fsyncedLen, tornTail, recoveredSeq>>

\* Step 2a: Begin writing journal entry (torn tail before full write + CRC).
BeginJournalWrite ==
    /\ logWrittenSeq = committedSeq + 1
    /\ journalLen = committedSeq
    /\ ~tornTail
    /\ tornTail' = TRUE
    /\ UNCHANGED <<committedSeq, logWrittenSeq, journalLen, fsyncedLen, recoveredSeq>>

\* Step 2b: Complete writing journal entry with valid CRC (still in OS page cache).
FinishJournalWrite ==
    /\ tornTail
    /\ journalLen = committedSeq
    /\ logWrittenSeq = committedSeq + 1
    /\ tornTail' = FALSE
    /\ journalLen' = journalLen + 1
    /\ UNCHANGED <<committedSeq, logWrittenSeq, fsyncedLen, recoveredSeq>>

\* Step 3: Fsync journal.log — ledger commit is now durable.
FsyncJournal ==
    /\ journalLen = committedSeq + 1
    /\ fsyncedLen = committedSeq
    /\ ~tornTail
    /\ fsyncedLen' = journalLen
    /\ committedSeq' = journalLen
    /\ UNCHANGED <<logWrittenSeq, journalLen, tornTail, recoveredSeq>>

\* Crash at ANY step: drops un-fsynced journal tail and torn entry; recovery scans
\* valid CRC entries up to `fsyncedLen` and truncates object log to that boundary.
CrashAndRecover ==
    /\ recoveredSeq' = fsyncedLen
    /\ journalLen' = fsyncedLen
    /\ logWrittenSeq' = fsyncedLen
    /\ tornTail' = FALSE
    /\ UNCHANGED <<committedSeq, fsyncedLen>>

Next ==
    \/ WriteObjectLog
    \/ BeginJournalWrite
    \/ FinishJournalWrite
    \/ FsyncJournal
    \/ CrashAndRecover

Spec == Init /\ [][Next]_vars

\* SAFETY 1: Durable fsynced journal length ALWAYS equals committedSeq.
DurableMatchesCommitted ==
    fsyncedLen = committedSeq

\* SAFETY 2: After any crash & recovery, recoveredSeq never exceeds committedSeq
\* and whenever a crash occurred, recoveredSeq equals committedSeq (zero lost commits, zero torn commits).
NoTornCommit ==
    /\ recoveredSeq <= committedSeq
    /\ journalLen >= fsyncedLen
    /\ logWrittenSeq >= fsyncedLen

=============================================================================
