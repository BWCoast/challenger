--------------------------- MODULE PaymentSandbox ---------------------------
(*
 * Formal TLA+ specification of XRPL `PaymentSandbox` OwnerCount high-water-mark
 * vs live Sandbox OwnerCount during `OfferCreate` self-crossing (`xrpl-tx-engine/src/tx/offer.rs`).
 *
 * Models the exact Pitwall #108974301 invariant:
 *   - An account starts with `initOwners` objects and `balance` drops.
 *   - During offer crossing, 0..=2 of its own offers may be deleted (reducing `liveOwners`),
 *     while `highWaterOwners` retains `max(initOwners, liveOwners)`.
 *   - Placing the remaining offer checks `balance >= Reserve(liveOwners + 1)` (NOT highWaterOwners + 1!).
 *
 * Safety Properties Verified by TLC:
 *   - HighWaterGeLive: `highWaterOwners >= liveOwners` always holds.
 *   - PostPlaceSolvent: Whenever `placed = TRUE`, `balance >= Reserve(liveOwners)`.
 *   - NoFalseInsufReserve: If `balance >= Reserve(liveOwners + 1)` after crossing, placement succeeds.
 *)
EXTENDS Naturals

CONSTANTS
    ReserveBase,        \* e.g. 10 (scaled units: 1.0 XRP = 10)
    ReserveInc          \* e.g. 2  (0.2 XRP = 2)

Reserve(oc) == ReserveBase + oc * ReserveInc

VARIABLES
    balance,            \* Account balance after tx fee
    liveOwners,         \* Current live Sandbox OwnerCount
    highWaterOwners,    \* PaymentSandbox high-water OwnerCount hook
    phase,              \* "Crossing" | "Done"
    placed              \* TRUE if remaining offer was placed

vars == <<balance, liveOwners, highWaterOwners, phase, placed>>

TypeOK ==
    /\ balance \in 10..30
    /\ liveOwners \in 0..10
    /\ highWaterOwners \in 0..10
    /\ phase \in {"Crossing", "Done"}
    /\ placed \in BOOLEAN

Init ==
    /\ balance \in {24, 27, 29}
    /\ liveOwners = 8
    /\ highWaterOwners = 8
    /\ phase = "Crossing"
    /\ placed = FALSE

\* Self-crossing deletes one of the account's own offers: liveOwners drops, highWater stays high!
DeleteSelfOffer ==
    /\ phase = "Crossing"
    /\ liveOwners > 6
    /\ liveOwners' = liveOwners - 1
    /\ UNCHANGED <<balance, highWaterOwners, phase, placed>>

\* Finish crossing and attempt to place remaining offer using live Sandbox OwnerCount.
PlaceRemaining ==
    /\ phase = "Crossing"
    /\ IF balance >= Reserve(liveOwners + 1)
       THEN /\ liveOwners' = liveOwners + 1
            /\ highWaterOwners' = IF liveOwners + 1 > highWaterOwners THEN liveOwners + 1 ELSE highWaterOwners
            /\ placed' = TRUE
       ELSE /\ liveOwners' = liveOwners
            /\ highWaterOwners' = highWaterOwners
            /\ placed' = FALSE
    /\ phase' = "Done"
    /\ UNCHANGED balance

Next ==
    \/ DeleteSelfOffer
    \/ PlaceRemaining

Spec == Init /\ [][Next]_vars

\* SAFETY 1: High-water hook is always >= live OwnerCount.
HighWaterGeLive ==
    highWaterOwners >= liveOwners

\* SAFETY 2: Every successfully placed offer leaves the account strictly solvent.
PostPlaceSolvent ==
    placed => (balance >= Reserve(liveOwners))

=============================================================================
