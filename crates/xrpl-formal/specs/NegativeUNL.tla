--------------------------- MODULE NegativeUNL ---------------------------
(*
 * Formal TLA+ specification of XRPL Negative UNL (XLS-? / rippled NegativeUNL)
 * dynamic quorum adjustment under disabled/offline validators.
 *
 * Models:
 *   - UNL of size N = |Honest \cup Byzantine|
 *   - Up to MaxDisabled = (N - 1) \div 4 validators may be placed on the Negative UNL
 *   - Effective quorum = max(ceil(0.6 * N), ceil(0.8 * (N - |Disabled|)))
 *     (matching rippled's 60% absolute floor + 80% of active UNL)
 *
 * Safety Properties Verified by TLC:
 *   - DisabledBound: |Disabled| never exceeds MaxDisabled.
 *   - EffectiveQuorumSafety: Any two effective quorums strictly intersect in at least
 *     one honest validator (even with |Byzantine| < N/5), preventing split-brain.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Honest,
    Byzantine

Validators == Honest \cup Byzantine
N == Cardinality(Validators)
MaxDisabled == (N - 1) \div 4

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
    disabled,       \* disabled \subseteq Validators
    flagLedger      \* logical flag-ledger epoch counter (bounded for finite model checking)

vars == <<disabled, flagLedger>>

TypeOK ==
    /\ disabled \subseteq Validators
    /\ flagLedger \in 0..4

Init ==
    /\ disabled = {}
    /\ flagLedger = 0

\* Add one offline validator to the Negative UNL at a flag ledger (respecting MaxDisabled).
DisableValidator(v) ==
    /\ flagLedger < 4
    /\ v \in Validators \ disabled
    /\ Cardinality(disabled) < MaxDisabled
    /\ disabled' = disabled \cup {v}
    /\ flagLedger' = flagLedger + 1

\* Re-enable a recovered validator from the Negative UNL at a flag ledger.
EnableValidator(v) ==
    /\ flagLedger < 4
    /\ v \in disabled
    /\ disabled' = disabled \ {v}
    /\ flagLedger' = flagLedger + 1

Next ==
    \/ \E v \in Validators : DisableValidator(v)
    \/ \E v \in Validators : EnableValidator(v)

Spec == Init /\ [][Next]_vars

\* SAFETY 1: Disabled set never exceeds MaxDisabled.
DisabledBound ==
    Cardinality(disabled) <= MaxDisabled

\* SAFETY 2: Effective quorum always satisfies BFT intersection: 2 * Q_eff > N + |Byzantine|.
EffectiveQuorumSafety ==
    LET q == EffectiveQuorum(Cardinality(disabled))
    IN  /\ q <= N
        /\ 2 * q > N + Cardinality(Byzantine)

=============================================================================
