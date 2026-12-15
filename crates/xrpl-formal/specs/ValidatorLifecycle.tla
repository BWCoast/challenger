------------------------- MODULE ValidatorLifecycle -------------------------
(*
 * Formal TLA+ specification of Challenger Validator `NodeRuntime` Lifecycle,
 * Anti-Double-Sign Watermark Persistence Across Crash/Restart, and Quorum
 * Override Positivity (`xrpl-validator/src/node.rs`, `config.rs`).
 *
 * Models:
 *   - `NodeRuntime` lifecycle state machine:
 *       Bootstrapping -> Syncing -> Validating (with fallback Validating -> Syncing
 *       if the node falls behind the network tip).
 *   - Two-step write-ahead anti-equivocation watermark protocol:
 *       1. `PrepareSign(s)` durably persists `diskWatermark = s` (`fsync`) BEFORE
 *          any validation signature is emitted.
 *       2. `EmitValidation` signs ledger `s` only while in `"Validating"` with
 *          `pendingWrite = diskWatermark > memWatermark`, then advances
 *          `memWatermark`.
 *   - `CrashRestart` at any point (including between `PrepareSign` and
 *     `EmitValidation`), resetting volatile state back to `"Bootstrapping"` and
 *     reloading `memWatermark` from durable `diskWatermark`.
 *   - `SetQuorumOverride(q)`: models `--quorum` positive clamp (`None` or
 *     `Some(q)` with `q >= 1`) and `effectiveQuorum >= 1`.
 *
 * Safety Properties Verified by TLC:
 *   - TypeOK: All state variables remain within their type domains.
 *   - SyncBeforeValidate: The validator never signs validations while
 *     `Bootstrapping` or `Syncing`.
 *   - NoEquivocationAcrossCrashRestart: Persisted `diskWatermark` prevents
 *     signing any `seq <= last_signed_seq` even across crashes; no sequence is
 *     ever signed more than once.
 *   - QuorumOverrideAlwaysPositive: `effectiveQuorum >= 1`, and whenever a
 *     quorum override is set it is strictly `>= 1` and equals `effectiveQuorum`.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    MaxSeq,      \* Maximum ledger sequence to model (e.g., 4)
    MaxQuorum,   \* Maximum quorum override value (e.g., 3)
    MaxCrashes   \* Maximum crash-restart cycles (e.g., 2)

ASSUME
    /\ MaxSeq \in Nat /\ MaxSeq >= 2
    /\ MaxQuorum \in Nat /\ MaxQuorum >= 1
    /\ MaxCrashes \in Nat /\ MaxCrashes >= 1

Phases == {"Bootstrapping", "Syncing", "Validating"}

VARIABLES
    phase,            \* Current NodeRuntime phase: Bootstrapping | Syncing | Validating
    networkTip,       \* Latest network validated ledger sequence (1..MaxSeq)
    localTip,         \* Locally synced & verified ledger sequence (0..MaxSeq)
    diskWatermark,    \* Durably persisted `last_signed_seq` on disk (0..MaxSeq)
    memWatermark,     \* In-memory `last_signed_seq` loaded on boot (0..MaxSeq)
    pendingWrite,     \* Write-ahead seq persisted to disk awaiting sign (0..MaxSeq)
    signedLog,        \* Set of <<seq, phase_at_sign>> for all emitted validations
    signedCount,      \* [1..MaxSeq -> 0..2]: total times each seq was ever signed
    quorumOverride,   \* 0 = None, 1..MaxQuorum = Some(q)
    effectiveQuorum,  \* Active validation quorum (1..MaxQuorum)
    crashes           \* Number of crash-restart cycles so far (0..MaxCrashes)

vars == <<
    phase, networkTip, localTip, diskWatermark, memWatermark,
    pendingWrite, signedLog, signedCount, quorumOverride,
    effectiveQuorum, crashes
>>

TypeOK ==
    /\ phase \in Phases
    /\ networkTip \in 1..MaxSeq
    /\ localTip \in 0..MaxSeq
    /\ diskWatermark \in 0..MaxSeq
    /\ memWatermark \in 0..MaxSeq
    /\ pendingWrite \in 0..MaxSeq
    /\ signedLog \subseteq ((1..MaxSeq) \X Phases)
    /\ signedCount \in [1..MaxSeq -> 0..2]
    /\ quorumOverride \in 0..MaxQuorum
    /\ effectiveQuorum \in 1..MaxQuorum
    /\ crashes \in 0..MaxCrashes

Init ==
    /\ phase = "Bootstrapping"
    /\ networkTip = 1
    /\ localTip = 0
    /\ diskWatermark = 0
    /\ memWatermark = 0
    /\ pendingWrite = 0
    /\ signedLog = {}
    /\ signedCount = [s \in 1..MaxSeq |-> 0]
    /\ quorumOverride = 0
    /\ effectiveQuorum = 1
    /\ crashes = 0

\* Network advances its validated ledger tip.
AdvanceNetworkTip ==
    /\ networkTip < MaxSeq
    /\ networkTip' = networkTip + 1
    /\ UNCHANGED <<
           phase, localTip, diskWatermark, memWatermark, pendingWrite,
           signedLog, signedCount, quorumOverride, effectiveQuorum, crashes
       >>

\* Complete local store / genesis / checkpoint bootstrap and enter Syncing.
FinishBootstrap ==
    /\ phase = "Bootstrapping"
    /\ phase' = "Syncing"
    /\ localTip' = IF localTip = 0 THEN 1 ELSE localTip
    /\ UNCHANGED <<
           networkTip, diskWatermark, memWatermark, pendingWrite,
           signedLog, signedCount, quorumOverride, effectiveQuorum, crashes
       >>

\* Catch up one verified ledger while Syncing.
SyncStep ==
    /\ phase = "Syncing"
    /\ localTip < networkTip
    /\ localTip' = localTip + 1
    /\ UNCHANGED <<
           phase, networkTip, diskWatermark, memWatermark, pendingWrite,
           signedLog, signedCount, quorumOverride, effectiveQuorum, crashes
       >>

\* Transition from Syncing to Validating only once caught up to networkTip.
EnterValidating ==
    /\ phase = "Syncing"
    /\ localTip = networkTip
    /\ localTip >= 1
    /\ phase' = "Validating"
    /\ UNCHANGED <<
           networkTip, localTip, diskWatermark, memWatermark, pendingWrite,
           signedLog, signedCount, quorumOverride, effectiveQuorum, crashes
       >>

\* Advance localTip in lockstep while Validating.
AdvanceLocalInValidating ==
    /\ phase = "Validating"
    /\ pendingWrite = 0
    /\ localTip < networkTip
    /\ localTip' = localTip + 1
    /\ UNCHANGED <<
           phase, networkTip, diskWatermark, memWatermark, pendingWrite,
           signedLog, signedCount, quorumOverride, effectiveQuorum, crashes
       >>

\* Drop back from Validating to Syncing if the node falls behind networkTip.
FallBehindToSync ==
    /\ phase = "Validating"
    /\ localTip < networkTip
    /\ phase' = "Syncing"
    /\ pendingWrite' = 0
    /\ UNCHANGED <<
           networkTip, localTip, diskWatermark, memWatermark,
           signedLog, signedCount, quorumOverride, effectiveQuorum, crashes
       >>

\* Step 1 of write-ahead anti-equivocation signing:
\* Durably persist `last_signed_seq = s` to disk BEFORE emitting a signature.
PrepareSign ==
    /\ phase = "Validating"
    /\ pendingWrite = 0
    /\ localTip >= 1
    /\ localTip > memWatermark
    /\ localTip > diskWatermark
    /\ diskWatermark' = localTip
    /\ pendingWrite' = localTip
    /\ UNCHANGED <<
           phase, networkTip, localTip, memWatermark,
           signedLog, signedCount, quorumOverride, effectiveQuorum, crashes
       >>

\* Step 2 of write-ahead anti-equivocation signing:
\* Emit validation signature only while Validating and strictly above `memWatermark`.
EmitValidation ==
    /\ phase = "Validating"
    /\ pendingWrite > 0
    /\ pendingWrite = diskWatermark
    /\ pendingWrite > memWatermark
    /\ signedCount[pendingWrite] < 2
    /\ signedLog' = signedLog \cup {<<pendingWrite, phase>>}
    /\ signedCount' = [signedCount EXCEPT ![pendingWrite] = @ + 1]
    /\ memWatermark' = pendingWrite
    /\ pendingWrite' = 0
    /\ UNCHANGED <<
           phase, networkTip, localTip, diskWatermark,
           quorumOverride, effectiveQuorum, crashes
       >>

\* Update or clear quorum override (0 = None, 1..MaxQuorum = Some(q) with q >= 1).
SetQuorumOverride(q) ==
    /\ q \in 0..MaxQuorum
    /\ q # quorumOverride
    /\ quorumOverride' = q
    /\ effectiveQuorum' = IF q > 0 THEN q ELSE 1
    /\ UNCHANGED <<
           phase, networkTip, localTip, diskWatermark, memWatermark,
           pendingWrite, signedLog, signedCount, crashes
       >>

\* Process crash at any point (including between PrepareSign and EmitValidation),
\* followed by restart in Bootstrapping that reloads `memWatermark` from durable disk.
CrashRestart ==
    /\ crashes < MaxCrashes
    /\ phase' = "Bootstrapping"
    /\ memWatermark' = diskWatermark
    /\ pendingWrite' = 0
    /\ crashes' = crashes + 1
    /\ UNCHANGED <<
           networkTip, localTip, diskWatermark,
           signedLog, signedCount, quorumOverride, effectiveQuorum
       >>

Next ==
    \/ AdvanceNetworkTip
    \/ FinishBootstrap
    \/ SyncStep
    \/ EnterValidating
    \/ AdvanceLocalInValidating
    \/ FallBehindToSync
    \/ PrepareSign
    \/ EmitValidation
    \/ \E q \in 0..MaxQuorum : SetQuorumOverride(q)
    \/ CrashRestart

Spec == Init /\ [][Next]_vars

\* SAFETY 1: Validator never signs validations while Bootstrapping or Syncing.
SyncBeforeValidate ==
    \A entry \in signedLog : entry[2] = "Validating"

\* SAFETY 2: Persisted watermark prevents signing `seq <= last_signed_seq` even across
\* crash/restart cycles; no sequence is ever signed more than once.
NoEquivocationAcrossCrashRestart ==
    /\ \A s \in 1..MaxSeq : signedCount[s] <= 1
    /\ \A s \in 1..MaxSeq : signedCount[s] > 0 => s <= diskWatermark
    /\ memWatermark <= diskWatermark

\* SAFETY 3: Quorum override (when set) and effective quorum are always strictly positive.
QuorumOverrideAlwaysPositive ==
    /\ effectiveQuorum >= 1
    /\ (quorumOverride # 0) => (quorumOverride >= 1 /\ effectiveQuorum = quorumOverride)

=============================================================================
