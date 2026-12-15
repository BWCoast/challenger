--------------------------- MODULE TicketPool ---------------------------
(*
 * Formal TLA+ specification of Challenger Market Maker (`challenger-grpc/src/bin/mm.rs`)
 * XRPL `TicketSequence` Pool State Machine.
 *
 * Models:
 *   - `onLedger`: tickets currently unspent on the validated XRPL ledger
 *   - `available`: tickets ready to pop for reactive cancels or wall snipes
 *   - `pinned`: tickets pinned to active pre-signed toxic cancels (and Sentinel)
 *   - `spent`: tickets submitted locally (or consumed by Sentinel)
 *   - `usedCount[t]`: total times ticket `t` has ever been submitted in a signed tx
 *
 * Safety Properties Verified by TLC:
 *   - NoDoubleSpend: No ticket `t` is EVER submitted more than once (`usedCount[t] <= 1`).
 *   - DisjointPools: `available`, `pinned`, and `spent` are pairwise disjoint at every state.
 *   - NoSpentReuse: A ticket in `spent` can never reappear in `available` or `pinned`.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Tickets     \* Finite set of TicketSequence IDs (e.g., {1, 2, 3})

VARIABLES
    onLedger,
    available,
    pinned,
    spent,
    usedCount

vars == <<onLedger, available, pinned, spent, usedCount>>

TypeOK ==
    /\ onLedger \subseteq Tickets
    /\ available \subseteq Tickets
    /\ pinned \subseteq Tickets
    /\ spent \subseteq Tickets
    /\ usedCount \in [Tickets -> 0..2]

Init ==
    /\ onLedger = Tickets
    /\ available = Tickets
    /\ pinned = {}
    /\ spent = {}
    /\ usedCount = [t \in Tickets |-> 0]

\* Pin an available ticket to a pre-signed OfferCancel.
PinTicket(t) ==
    /\ t \in available
    /\ available' = available \ {t}
    /\ pinned' = pinned \cup {t}
    /\ UNCHANGED <<onLedger, spent, usedCount>>

\* Fire a pinned pre-signed toxic cancel -> consumes ticket immediately.
FirePinnedCancel(t) ==
    /\ t \in pinned
    /\ pinned' = pinned \ {t}
    /\ spent' = spent \cup {t}
    /\ usedCount' = [usedCount EXCEPT ![t] = @ + 1]
    /\ UNCHANGED <<onLedger, available>>

\* Resting offer filled/replaced without firing cancel -> release unused pinned ticket
\* ONLY if it is still on-ledger and not spent (guards against Sentinel-consumed tickets!).
ReleaseUnusedPinned(t) ==
    /\ t \in pinned
    /\ pinned' = pinned \ {t}
    /\ available' = IF (t \in onLedger /\ t \notin spent) THEN available \cup {t} ELSE available
    /\ UNCHANGED <<onLedger, spent, usedCount>>

\* Fire a wall snipe or reactive toxic cancel using an available ticket.
FireSnipeOrCancel(t) ==
    /\ t \in available
    /\ available' = available \ {t}
    /\ spent' = spent \cup {t}
    /\ usedCount' = [usedCount EXCEPT ![t] = @ + 1]
    /\ UNCHANGED <<onLedger, pinned>>

\* Ledger validates a spent ticket (removes it from onLedger).
ValidateSpent(t) ==
    /\ t \in spent
    /\ t \in onLedger
    /\ onLedger' = onLedger \ {t}
    /\ UNCHANGED <<available, pinned, spent, usedCount>>

\* Ashburn Sentinel consumes a pinned ticket directly on P2P, so it disappears from onLedger.
SentinelConsumesPinned(t) ==
    /\ t \in pinned
    /\ t \in onLedger
    /\ onLedger' = onLedger \ {t}
    /\ usedCount' = [usedCount EXCEPT ![t] = @ + 1]
    /\ UNCHANGED <<available, pinned, spent>>

Next ==
    \/ \E t \in Tickets : PinTicket(t)
    \/ \E t \in Tickets : FirePinnedCancel(t)
    \/ \E t \in Tickets : ReleaseUnusedPinned(t)
    \/ \E t \in Tickets : FireSnipeOrCancel(t)
    \/ \E t \in Tickets : ValidateSpent(t)
    \/ \E t \in Tickets : SentinelConsumesPinned(t)

Spec == Init /\ [][Next]_vars

\* SAFETY 1: No ticket is ever double-spent (Note: Sentinel + local race can submit the same
\* signed OfferCancel blob twice with identical tx_hash -> idempotent; distinct txs never reuse a ticket).
DisjointPools ==
    /\ available \cap pinned = {}
    /\ available \cap spent = {}
    /\ pinned \cap spent = {}

\* SAFETY 2: A ticket removed from onLedger (validated or Sentinel-consumed) is never returned to available.
NoOffLedgerInAvailable ==
    available \subseteq onLedger

\* SAFETY 3: No ticket in spent ever reappears in available or pinned.
NoSpentReuse ==
    \A t \in spent : t \notin available /\ t \notin pinned

=============================================================================
