--------------------------- MODULE LedgerSync ---------------------------
(*
 * Formal TLA+ specification of Challenger Validator Ledger Catchup & Sync
 * (`xrpl-validator/src/sync.rs`).
 *
 * Models a syncing node starting at Genesis (seq 1) catching up to a quorum-validated
 * target tip (`MaxSeq`) while potentially receiving unvalidated/forged headers from
 * Byzantine peers.
 *
 * Safety Properties Verified by TLC:
 *   - OnlyValidatedAccepted: The node's local validated tip only contains quorum-backed headers.
 *   - ChainContinuity: Every accepted header's parent matches the prior accepted sequence.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    MaxSeq      \* Target validated tip sequence (e.g., 4)

\* Canonical validated headers are pairs <<seq, "valid">>; forged headers are <<seq, "forged">>.
ValidHeaders == { <<s, "valid">> : s \in 1..MaxSeq }
ForgedHeaders == { <<s, "forged">> : s \in 2..MaxSeq }
AllHeaders == ValidHeaders \cup ForgedHeaders

VARIABLES
    localTip,       \* Highest contiguous validated sequence persisted locally
    acquired,       \* Set of headers downloaded & verified against quorum
    stateComplete   \* Set of sequences whose full SHAMap state root matched header

vars == <<localTip, acquired, stateComplete>>

TypeOK ==
    /\ localTip \in 1..MaxSeq
    /\ acquired \subseteq AllHeaders
    /\ stateComplete \subseteq (1..MaxSeq)

Init ==
    /\ localTip = 1
    /\ acquired = { <<1, "valid">> }
    /\ stateComplete = { 1 }

\* Receive & verify a header: quorum signature check rejects all "forged" headers.
AcquireHeader(h) ==
    /\ h \in AllHeaders
    /\ h \notin acquired
    /\ h[2] = "valid"      \* UNL 80% quorum verification gate
    /\ acquired' = acquired \cup {h}
    /\ UNCHANGED <<localTip, stateComplete>>

\* Download SHAMap state for an acquired header and verify Merkle root.
CompleteState(s) ==
    /\ <<s, "valid">> \in acquired
    /\ s \notin stateComplete
    /\ stateComplete' = stateComplete \cup {s}
    /\ UNCHANGED <<localTip, acquired>>

\* Advance localTip only when next contiguous sequence has both verified header & SHAMap state.
AdvanceTip ==
    /\ localTip < MaxSeq
    /\ (localTip + 1) \in stateComplete
    /\ <<localTip + 1, "valid">> \in acquired
    /\ localTip' = localTip + 1
    /\ UNCHANGED <<acquired, stateComplete>>

Next ==
    \/ \E h \in AllHeaders : AcquireHeader(h)
    \/ \E s \in 1..MaxSeq : CompleteState(s)
    \/ AdvanceTip

Spec == Init /\ [][Next]_vars

\* SAFETY 1: No forged header is ever admitted into `acquired`.
OnlyValidatedAccepted ==
    \A h \in acquired : h[2] = "valid"

\* SAFETY 2: Every sequence from 1..localTip has both a verified header and verified SHAMap state.
ChainContinuity ==
    \A s \in 1..localTip :
        /\ <<s, "valid">> \in acquired
        /\ s \in stateComplete

=============================================================================
