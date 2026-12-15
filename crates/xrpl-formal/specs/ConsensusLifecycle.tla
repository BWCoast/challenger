------------------------- MODULE ConsensusLifecycle -------------------------
(*
 * Formal TLA+ specification of the multi-round XRPL Consensus lifecycle
 * (Challenger `xrpl-consensus`).
 *
 * Models:
 *   - Multi-round `ConsensusPhase` transitions: `Open -> Establish -> Accepted -> Open`.
 *   - `SwitchLCL`: wrong-LCL branch switch when the preferred ledger diverges,
 *     resetting the validator's phase back to `Open` on the new `(lclSeq, lclBranch)`.
 *   - Monotonic `SeqEnforcer` validation signing (`try_advance_monotonic`) across
 *     consecutive rounds and branch switches (never expires, never double-signs).
 *   - Both multi-validator quorum mode (`solo = FALSE`, requiring >= `Quorum`
 *     validators in `Establish` on the same `(lclSeq, lclBranch)`) and solo-self-UNL
 *     mode (`solo = TRUE`).
 *
 * Safety Invariants Verified by TLC:
 *   - TypeOK
 *   - NoDoubleSignAcrossRounds
 *   - AcceptedRequiresQuorumOrSolo
 *   - SwitchLCLResetsToOpen
 *)
EXTENDS Naturals, FiniteSets, Sequences

CONSTANTS
    Honest,         \* Set of honest validators
    Branches,       \* Set of competing ledger branch identifiers
    MaxRound,       \* Maximum ledger sequence modeled (e.g., 3)
    Quorum          \* Quorum threshold for non-solo acceptance

ASSUME
    /\ Cardinality(Honest) >= 1
    /\ Cardinality(Branches) >= 2
    /\ MaxRound >= 2
    /\ Quorum >= 1
    /\ Quorum <= Cardinality(Honest)

NoLcl == <<>>
LclPairs == (0..MaxRound) \X Branches

VARIABLES
    solo,               \* BOOLEAN: TRUE = solo self-UNL mode, FALSE = quorum mode
    phase,              \* [Honest -> {"Open", "Establish", "Accepted"}]
    lclSeq,             \* [Honest -> 0..MaxRound]
    lclBranch,          \* [Honest -> Branches]
    roundLcl,           \* [Honest -> LclPairs \cup {NoLcl}] LCL bound to Establish/Accepted
    justSwitched,       \* [Honest -> BOOLEAN] TRUE immediately after SwitchLCL until Establish
    establishSupport,   \* [0..(MaxRound-1) -> [Branches -> SUBSET Honest]]
    seqWatermark,       \* [Honest -> 0..MaxRound] monotonic SeqEnforcer watermark
    signedHistory       \* [Honest -> Seq(1..MaxRound)] chronological signed validation seqs

vars == <<solo, phase, lclSeq, lclBranch, roundLcl, justSwitched,
          establishSupport, seqWatermark, signedHistory>>

TypeOK ==
    /\ solo \in BOOLEAN
    /\ phase \in [Honest -> {"Open", "Establish", "Accepted"}]
    /\ lclSeq \in [Honest -> 0..MaxRound]
    /\ lclBranch \in [Honest -> Branches]
    /\ roundLcl \in [Honest -> LclPairs \cup {NoLcl}]
    /\ justSwitched \in [Honest -> BOOLEAN]
    /\ establishSupport \in [0..(MaxRound - 1) -> [Branches -> SUBSET Honest]]
    /\ seqWatermark \in [Honest -> 0..MaxRound]
    /\ \A v \in Honest :
         /\ signedHistory[v] \in Seq(1..MaxRound)
         /\ Len(signedHistory[v]) <= MaxRound

Init ==
    /\ solo \in BOOLEAN
    /\ phase = [v \in Honest |-> "Open"]
    /\ lclSeq = [v \in Honest |-> 0]
    /\ lclBranch \in [Honest -> Branches]
    /\ roundLcl = [v \in Honest |-> NoLcl]
    /\ justSwitched = [v \in Honest |-> FALSE]
    /\ establishSupport = [s \in 0..(MaxRound - 1) |-> [b \in Branches |-> {}]]
    /\ seqWatermark = [v \in Honest |-> 0]
    /\ signedHistory = [v \in Honest |-> <<>>]

\* Validator v closes its open ledger and enters Establish on its current (lclSeq, lclBranch).
EnterEstablish(v) ==
    /\ phase[v] = "Open"
    /\ lclSeq[v] < MaxRound
    /\ phase' = [phase EXCEPT ![v] = "Establish"]
    /\ roundLcl' = [roundLcl EXCEPT ![v] = <<lclSeq[v], lclBranch[v]>>]
    /\ justSwitched' = [justSwitched EXCEPT ![v] = FALSE]
    /\ establishSupport' =
         [establishSupport EXCEPT ![lclSeq[v]][lclBranch[v]] = @ \cup {v}]
    /\ UNCHANGED <<solo, lclSeq, lclBranch, seqWatermark, signedHistory>>

\* Validator v reaches consensus and transitions Establish -> Accepted for targetSeq = lclSeq[v] + 1.
\* Requires either solo mode or >= Quorum validators having established on (lclSeq[v], lclBranch[v]).
\* Validation signing is guarded by monotonic SeqEnforcer (`targetSeq > seqWatermark[v]`).
AcceptRound(v) ==
    /\ phase[v] = "Establish"
    /\ lclSeq[v] < MaxRound
    /\ solo \/ Cardinality(establishSupport[lclSeq[v]][lclBranch[v]]) >= Quorum
    /\ LET targetSeq == lclSeq[v] + 1
       IN /\ phase' = [phase EXCEPT ![v] = "Accepted"]
          /\ IF targetSeq > seqWatermark[v]
             THEN /\ seqWatermark' = [seqWatermark EXCEPT ![v] = targetSeq]
                  /\ signedHistory' = [signedHistory EXCEPT ![v] = Append(@, targetSeq)]
             ELSE UNCHANGED <<seqWatermark, signedHistory>>
    /\ UNCHANGED <<solo, lclSeq, lclBranch, roundLcl, justSwitched, establishSupport>>

\* Validator v advances from Accepted to Open for the next ledger sequence on the same branch.
StartNextRound(v) ==
    /\ phase[v] = "Accepted"
    /\ lclSeq[v] < MaxRound
    /\ lclSeq' = [lclSeq EXCEPT ![v] = @ + 1]
    /\ phase' = [phase EXCEPT ![v] = "Open"]
    /\ roundLcl' = [roundLcl EXCEPT ![v] = NoLcl]
    /\ justSwitched' = [justSwitched EXCEPT ![v] = FALSE]
    /\ UNCHANGED <<solo, lclBranch, establishSupport, seqWatermark, signedHistory>>

\* Validator v detects a wrong LCL and switches to a different (newSeq, newBranch).
\* Switching LCL ALWAYS resets phase to Open and clears any Establish/Accepted round binding.
SwitchLCL(v, newSeq, newBranch) ==
    /\ newSeq \in 0..(MaxRound - 1)
    /\ newBranch \in Branches
    /\ <<newSeq, newBranch>> # <<lclSeq[v], lclBranch[v]>>
    /\ lclSeq' = [lclSeq EXCEPT ![v] = newSeq]
    /\ lclBranch' = [lclBranch EXCEPT ![v] = newBranch]
    /\ phase' = [phase EXCEPT ![v] = "Open"]
    /\ roundLcl' = [roundLcl EXCEPT ![v] = NoLcl]
    /\ justSwitched' = [justSwitched EXCEPT ![v] = TRUE]
    /\ UNCHANGED <<solo, establishSupport, seqWatermark, signedHistory>>

Next ==
    \/ \E v \in Honest : EnterEstablish(v)
    \/ \E v \in Honest : AcceptRound(v)
    \/ \E v \in Honest : StartNextRound(v)
    \/ \E v \in Honest, s \in 0..(MaxRound - 1), b \in Branches : SwitchLCL(v, s, b)

Spec == Init /\ [][Next]_vars

\* SAFETY INVARIANT 1: An honest validator never signs two validations at the same
\* or lower sequence across consecutive rounds or branch switches (monotonic SeqEnforcer).
NoDoubleSignAcrossRounds ==
    \A v \in Honest :
        /\ \A i, j \in 1..Len(signedHistory[v]) :
             i < j => signedHistory[v][i] < signedHistory[v][j]
        /\ (Len(signedHistory[v]) = 0 => seqWatermark[v] = 0)
        /\ (Len(signedHistory[v]) > 0 =>
              seqWatermark[v] = signedHistory[v][Len(signedHistory[v])])

\* SAFETY INVARIANT 2: Entering Accepted requires either solo mode or >= Quorum
\* validators participating on the same (lclSeq, lclBranch).
AcceptedRequiresQuorumOrSolo ==
    \A v \in Honest :
        phase[v] = "Accepted" =>
            /\ lclSeq[v] < MaxRound
            /\ (solo \/ Cardinality(establishSupport[lclSeq[v]][lclBranch[v]]) >= Quorum)

\* SAFETY INVARIANT 3: Switching LCL always resets the validator to Open and never
\* leaves a stale Establish or Accepted state bound to the old ledger.
SwitchLCLResetsToOpen ==
    \A v \in Honest :
        /\ (justSwitched[v] => phase[v] = "Open" /\ roundLcl[v] = NoLcl)
        /\ (phase[v] \in {"Establish", "Accepted"} =>
              roundLcl[v] = <<lclSeq[v], lclBranch[v]>>)

=============================================================================
