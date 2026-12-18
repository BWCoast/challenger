--------------------------- MODULE NegativeUNL ---------------------------
(*
 * Formal TLA+ specification of XRPL Negative UNL (rippled NegativeUNL)
 * dynamic quorum adjustment and `ValidationTracker` acquiring/preemption
 * (`xrpl-consensus/src/validation.rs`).
 *
 * Models:
 *   - UNL of size N = |Honest \cup Byzantine|
 *   - Up to MaxDisabled = (N - 1) \div 4 validators on the Negative UNL
 *   - Effective quorum = max(ceil(0.6 * N), ceil(0.8 * (N - |Disabled|)))
 *   - Peer validations on an unacquired fork ledger:
 *       "None" | "Partial" (!is_full) | "Full" (is_full)
 *   - `acquiringPeers` and `AcqPreempt` matching `ValidationTracker::add`,
 *     `set_negative_unl`, `expire`, and `get_preferred` (`acq_preempt`).
 *
 * Safety Properties Verified by TLC:
 *   - DisabledBound: |Disabled| never exceeds MaxDisabled.
 *   - EffectiveQuorumSafety: Any two effective quorums strictly intersect in
 *     at least one honest validator (`2*Q_eff > N + |Byzantine|`).
 *   - AcquiringExcludesPartialAndDisabled: Partial (`!is_full`) and Negative-UNL
 *     validations are never retained in `acquiringPeers`.
 *   - PartialAndNegativeUNLNeverPreempt: Partial validations, Negative-UNL
 *     validations, and <20% Byzantine full validations can NEVER trigger
 *     `acq_preempt` without active non-disabled honest full-validation quorum.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Honest,
    Byzantine

Validators == Honest \cup Byzantine
N == Cardinality(Validators)
MaxDisabled == (N - 1) \div 4
ValKinds == {"None", "Partial", "Full"}

ASSUME
    /\ Honest \cap Byzantine = {}
    /\ N >= 5
    /\ 5 * Cardinality(Byzantine) < N

CeilDiv(a, b) == (a + b - 1) \div b

EffectiveQuorum(disabledCount) ==
    LET active == N - disabledCount
        q80    == CeilDiv(80 * active, 100)
        q60    == CeilDiv(60 * N, 100)
    IN IF q80 >= q60 THEN q80 ELSE q60

VARIABLES
    disabled,       \* disabled \subseteq Validators (Negative UNL)
    valState,       \* [Validators -> ValKinds] latest validation on unacquired fork
    acquiringPeers  \* subset of Validators currently stored in `acquiring`

vars == <<disabled, valState, acquiringPeers>>

TypeOK ==
    /\ disabled \subseteq Validators
    /\ valState \in [Validators -> ValKinds]
    /\ acquiringPeers \subseteq Validators

Init ==
    /\ disabled = {}
    /\ valState = [v \in Validators |-> "None"]
    /\ acquiringPeers = {}

\* Validator v submits a validation (Partial or Full) for the unacquired fork.
\* Mirrors `ValidationTracker::add` -> `insert_trie_for`:
\* removes old entry first, and admits into `acquiring` iff `is_full /\ ~disabled`.
SubmitValidation(v, kind) ==
    /\ kind \in {"Partial", "Full"}
    /\ valState[v] # kind
    /\ valState' = [valState EXCEPT ![v] = kind]
    /\ acquiringPeers' =
         IF kind = "Full" /\ v \notin disabled
         THEN acquiringPeers \cup {v}
         ELSE acquiringPeers \ {v}
    /\ UNCHANGED <<disabled>>

\* ValidationTracker::expire prunes stale current validation and acquiring entry.
ExpireValidation(v) ==
    /\ valState[v] # "None"
    /\ valState' = [valState EXCEPT ![v] = "None"]
    /\ acquiringPeers' = acquiringPeers \ {v}
    /\ UNCHANGED <<disabled>>

\* Add an offline validator to the Negative UNL (respecting MaxDisabled) and
\* immediately reconcile `acquiring` (`ValidationTracker::set_negative_unl`).
DisableValidator(v) ==
    /\ v \in Validators \ disabled
    /\ Cardinality(disabled) < MaxDisabled
    /\ disabled' = disabled \cup {v}
    /\ acquiringPeers' = acquiringPeers \ {v}
    /\ UNCHANGED <<valState>>

\* Re-enable a recovered validator from the Negative UNL and reconcile `acquiring`.
EnableValidator(v) ==
    /\ v \in disabled
    /\ disabled' = disabled \ {v}
    /\ acquiringPeers' =
         IF valState[v] = "Full"
         THEN acquiringPeers \cup {v}
         ELSE acquiringPeers \ {v}
    /\ UNCHANGED <<valState>>

Next ==
    \/ \E v \in Validators, kind \in {"Partial", "Full"} : SubmitValidation(v, kind)
    \/ \E v \in Validators : ExpireValidation(v)
    \/ \E v \in Validators : DisableValidator(v)
    \/ \E v \in Validators : EnableValidator(v)

Spec == Init /\ [][Next]_vars

EligibleAcquiring ==
    {v \in acquiringPeers : v \notin disabled /\ valState[v] = "Full"}

AcqPreempt ==
    Cardinality(EligibleAcquiring) >= EffectiveQuorum(Cardinality(disabled))

\* SAFETY 1: Disabled set never exceeds MaxDisabled.
DisabledBound ==
    Cardinality(disabled) <= MaxDisabled

\* SAFETY 2: Effective quorum always satisfies BFT intersection: 2 * Q_eff > N + |Byzantine|.
EffectiveQuorumSafety ==
    LET q == EffectiveQuorum(Cardinality(disabled))
    IN  /\ q <= N
        /\ 2 * q > N + Cardinality(Byzantine)

\* SAFETY 3: Partial (!is_full) and Negative-UNL validators are never retained in acquiring.
AcquiringExcludesPartialAndDisabled ==
    \A v \in acquiringPeers : valState[v] = "Full" /\ v \notin disabled

\* SAFETY 4: Partial and Negative-UNL validations (even combined with all <20% Byzantine
\* full validations) can NEVER trigger `acq_preempt`.
PartialAndNegativeUNLNeverPreempt ==
    LET activeFull == {v \in Validators : valState[v] = "Full" /\ v \notin disabled}
        q          == EffectiveQuorum(Cardinality(disabled))
    IN  /\ (Cardinality(activeFull) < q => ~AcqPreempt)
        /\ ((\A h \in Honest \ disabled : valState[h] # "Full") => ~AcqPreempt)

=============================================================================
