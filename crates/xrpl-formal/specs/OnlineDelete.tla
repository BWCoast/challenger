--------------------------- MODULE OnlineDelete ---------------------------
(*
 * Formal TLA+ specification of Challenger Validator Online Delete,
 * Active Snapshot Pinning, and Validated Tip Advancement
 * (`xrpl-validator/src/tx_store.rs`, `ledger_store.rs`, `handle.rs`).
 *
 * Models:
 *   - Monotonic validated tip advancement (`AdvanceTip`), persisting each new
 *     validated ledger into `storedLedgers`.
 *   - Concurrent RPC / sync readers (`Readers`) dynamically pinning (`PinSnapshot`)
 *     and releasing (`ReleaseSnapshot`) immutable `Arc` snapshots of any stored ledger.
 *   - Background `online_delete` pruning (`OnlineDelete`) reclaiming ledgers older
 *     than the configured `Retention` window ONLY when they are neither the active
 *     validated tip nor pinned by any concurrent reader.
 *
 * Safety Properties Verified by TLC:
 *   - TypeOK: All state variables remain within their type domains.
 *   - OnlineDeleteNeverPrunesTip: The current validated tip is always present in
 *     `storedLedgers` and is never pruned.
 *   - OnlineDeleteNeverPrunesPinnedSnapshot: Every ledger pinned by an active
 *     reader remains present in `storedLedgers` until all pins are released.
 *   - RetentionWindowPreserved: Every validated ledger within the active retention
 *     window `(validatedTip - Retention + 1)..validatedTip` remains stored.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    MaxSeq,      \* Maximum validated ledger sequence to model (e.g., 6)
    Retention,   \* online_delete retention window in ledgers (e.g., 2, >= 1)
    Readers      \* Finite set of concurrent snapshot readers (e.g., {1, 2})

ASSUME
    /\ MaxSeq \in Nat /\ MaxSeq >= 2
    /\ Retention \in Nat /\ Retention >= 1
    /\ IsFiniteSet(Readers) /\ Readers # {}

VARIABLES
    validatedTip,    \* Highest validated ledger sequence (1..MaxSeq)
    storedLedgers,   \* Set of ledger sequences currently retained on disk / in store
    pinnedBy,        \* [Readers -> 0..MaxSeq]: 0 = unpinned, s > 0 = pinned ledger seq
    prunedWatermark  \* Highest ledger sequence pruned so far (0..MaxSeq)

vars == <<validatedTip, storedLedgers, pinnedBy, prunedWatermark>>

TypeOK ==
    /\ validatedTip \in 1..MaxSeq
    /\ storedLedgers \subseteq (1..MaxSeq)
    /\ pinnedBy \in [Readers -> (0..MaxSeq)]
    /\ prunedWatermark \in 0..MaxSeq

Init ==
    /\ validatedTip = 1
    /\ storedLedgers = {1}
    /\ pinnedBy = [r \in Readers |-> 0]
    /\ prunedWatermark = 0

\* Advance the validated tip by 1 and persist the new validated ledger.
AdvanceTip ==
    /\ validatedTip < MaxSeq
    /\ validatedTip' = validatedTip + 1
    /\ storedLedgers' = storedLedgers \cup {validatedTip + 1}
    /\ UNCHANGED <<pinnedBy, prunedWatermark>>

\* A reader acquires an immutable Arc snapshot pin on any currently stored ledger.
PinSnapshot(r, s) ==
    /\ r \in Readers
    /\ pinnedBy[r] = 0
    /\ s \in storedLedgers
    /\ pinnedBy' = [pinnedBy EXCEPT ![r] = s]
    /\ UNCHANGED <<validatedTip, storedLedgers, prunedWatermark>>

\* A reader drops its Arc snapshot pin.
ReleaseSnapshot(r) ==
    /\ r \in Readers
    /\ pinnedBy[r] # 0
    /\ pinnedBy' = [pinnedBy EXCEPT ![r] = 0]
    /\ UNCHANGED <<validatedTip, storedLedgers, prunedWatermark>>

\* online_delete prunes an aged ledger strictly outside the retention window
\* once no active reader holds a snapshot pin on it.
OnlineDelete(s) ==
    /\ s \in storedLedgers
    /\ validatedTip > Retention
    /\ s <= validatedTip - Retention
    /\ s < validatedTip
    /\ \A r \in Readers : pinnedBy[r] # s
    /\ storedLedgers' = storedLedgers \ {s}
    /\ prunedWatermark' = IF s > prunedWatermark THEN s ELSE prunedWatermark
    /\ UNCHANGED <<validatedTip, pinnedBy>>

Next ==
    \/ AdvanceTip
    \/ \E r \in Readers, s \in 1..MaxSeq : PinSnapshot(r, s)
    \/ \E r \in Readers : ReleaseSnapshot(r)
    \/ \E s \in 1..MaxSeq : OnlineDelete(s)

Spec == Init /\ [][Next]_vars

\* SAFETY 1: The validated tip is never pruned by online_delete.
OnlineDeleteNeverPrunesTip ==
    validatedTip \in storedLedgers

\* SAFETY 2: No ledger pinned by an active reader is ever pruned.
OnlineDeleteNeverPrunesPinnedSnapshot ==
    \A r \in Readers :
        pinnedBy[r] # 0 => pinnedBy[r] \in storedLedgers

\* SAFETY 3: Ledgers inside the active retention window are always preserved.
RetentionWindowPreserved ==
    \A s \in 1..validatedTip :
        (validatedTip < Retention \/ s > validatedTip - Retention)
            => s \in storedLedgers

=============================================================================
