--------------------------- MODULE XRPLConsensus ---------------------------
(*
 * Formal TLA+ specification of the XRPL Consensus Protocol (Challenger xrpl-consensus).
 *
 * Models:
 *   - Honest validators (`Honest`) and Byzantine validators (`Byzantine`), with |Byzantine| < |Validators| / 5.
 *   - Avalanche phases (`Init -> Mid -> Late -> Stuck`) with monotonically increasing thresholds.
 *   - Validation at 80% supermajority quorum (`Quorum`).
 *   - Anti-equivocation (`SeqEnforcer`): an honest validator validates at most one ledger per sequence.
 *
 * Safety Properties Verified by TLC:
 *   - Agreement: No two honest validators ever validate conflicting ledgers at the same sequence.
 *   - NoHonestEquivocation: Each honest validator validates at most one ledger hash per round.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Honest,         \* Set of honest validators
    Byzantine,      \* Set of Byzantine validators
    Ledgers,        \* Set of candidate ledger hashes
    Quorum          \* 80% supermajority threshold (e.g., 4 for 5 validators)

Validators == Honest \cup Byzantine

ASSUME
    /\ Honest \cap Byzantine = {}
    /\ Cardinality(Validators) >= 1
    /\ 2 * Quorum > Cardinality(Validators) + Cardinality(Byzantine)

VARIABLES
    phase,          \* phase[v] \in {"Open", "Establish", "Accepted"}
    avStage,        \* avStage[v] \in {"Init", "Mid", "Late", "Stuck"}
    proposal,       \* proposal[v] \in Ledgers
    voted,          \* voted[v] \in SUBSET Ledgers (validations emitted by v; honest <= 1)
    validated       \* validated[v] \in SUBSET Ledgers (ledgers observed at >= Quorum by v)

vars == <<phase, avStage, proposal, voted, validated>>

AvThreshold(s) ==
    CASE s = "Init"  -> 50
      [] s = "Mid"   -> 65
      [] s = "Late"  -> 70
      [] s = "Stuck" -> 95

NextAvStage(s) ==
    CASE s = "Init"  -> "Mid"
      [] s = "Mid"   -> "Late"
      [] s = "Late"  -> "Stuck"
      [] s = "Stuck" -> "Stuck"

TypeOK ==
    /\ phase \in [Honest -> {"Open", "Establish", "Accepted"}]
    /\ avStage \in [Honest -> {"Init", "Mid", "Late", "Stuck"}]
    /\ proposal \in [Honest -> Ledgers]
    /\ voted \in [Validators -> SUBSET Ledgers]
    /\ validated \in [Honest -> SUBSET Ledgers]

Init ==
    /\ phase = [v \in Honest |-> "Open"]
    /\ avStage = [v \in Honest |-> "Init"]
    /\ proposal \in [Honest -> Ledgers]
    /\ voted = [v \in Validators |-> {}]
    /\ validated = [v \in Honest |-> {}]

\* Honest validator enters Establish phase from Open.
EnterEstablish(v) ==
    /\ phase[v] = "Open"
    /\ phase' = [phase EXCEPT ![v] = "Establish"]
    /\ UNCHANGED <<avStage, proposal, voted, validated>>

\* Honest validator advances avalanche stage (Init -> Mid -> Late -> Stuck).
AdvanceAvalanche(v) ==
    /\ phase[v] = "Establish"
    /\ avStage[v] # "Stuck"
    /\ avStage' = [avStage EXCEPT ![v] = NextAvStage(@)]
    /\ UNCHANGED <<phase, proposal, voted, validated>>

\* Honest validator adopts a ledger proposal supported by peers during Establish.
AdoptProposal(v, l) ==
    /\ phase[v] = "Establish"
    /\ l \in Ledgers
    /\ proposal' = [proposal EXCEPT ![v] = l]
    /\ UNCHANGED <<phase, avStage, voted, validated>>

\* Honest validator accepts and signs a validation for its current proposal.
\* SeqEnforcer guarantees an honest validator emits at most ONE validation per sequence.
AcceptAndVote(v) ==
    /\ phase[v] = "Establish"
    /\ voted[v] = {}
    /\ phase' = [phase EXCEPT ![v] = "Accepted"]
    /\ voted' = [voted EXCEPT ![v] = {proposal[v]}]
    /\ UNCHANGED <<avStage, proposal, validated>>

\* Byzantine validator may equivocate by voting for any subset of candidate ledgers.
ByzantineVote(b, l) ==
    /\ b \in Byzantine
    /\ l \in Ledgers
    /\ l \notin voted[b]
    /\ voted' = [voted EXCEPT ![b] = @ \cup {l}]
    /\ UNCHANGED <<phase, avStage, proposal, validated>>

\* Honest validator observes a ledger `l` reaching >= Quorum validations.
ObserveValidation(v, l) ==
    /\ l \in Ledgers
    /\ l \notin validated[v]
    /\ Cardinality({w \in Validators : l \in voted[w]}) >= Quorum
    /\ validated' = [validated EXCEPT ![v] = @ \cup {l}]
    /\ UNCHANGED <<phase, avStage, proposal, voted>>

Next ==
    \/ \E v \in Honest : EnterEstablish(v)
    \/ \E v \in Honest : AdvanceAvalanche(v)
    \/ \E v \in Honest, l \in Ledgers : AdoptProposal(v, l)
    \/ \E v \in Honest : AcceptAndVote(v)
    \/ \E b \in Byzantine, l \in Ledgers : ByzantineVote(b, l)
    \/ \E v \in Honest, l \in Ledgers : ObserveValidation(v, l)

Spec == Init /\ [][Next]_vars

\* SAFETY INVARIANT 1: No two honest validators ever validate conflicting ledgers.
Agreement ==
    \A v1, v2 \in Honest :
        \A l1 \in validated[v1], l2 \in validated[v2] :
            l1 = l2

\* SAFETY INVARIANT 2: Every honest validator signs at most one ledger per sequence (SeqEnforcer).
NoHonestEquivocation ==
    \A v \in Honest : Cardinality(voted[v]) <= 1

\* SAFETY INVARIANT 3: Avalanche thresholds are bounded in [50, 95].
AvalancheBounds ==
    \A v \in Honest : AvThreshold(avStage[v]) >= 50 /\ AvThreshold(avStage[v]) <= 95

=============================================================================
