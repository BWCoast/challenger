--------------------------- MODULE PreferredBranch ---------------------------
(*
 * Formal TLA+ specification of XRPL `LedgerTrie` Preferred-Branch Selection
 * and Wrong-LCL Recovery (`xrpl-consensus/src/trie.rs`).
 *
 * Models a fork tree rooted at Genesis `G` with two competing branches `A` and `B`:
 *   G -> A1 -> A2
 *   G -> B1
 * Validators move their tip validation forward monotonically (never regressing).
 *
 * Safety Properties Verified by TLC:
 *   - NoSplitQuorum: Conflicting branches `A1` and `B1` can never both reach Quorum.
 *   - QuorumImpliesPreferred: If any branch reaches Quorum, it strictly beats the conflicting branch.
 *)
EXTENDS Naturals, FiniteSets

CONSTANTS
    Honest,         \* Honest validators
    Byzantine,      \* Byzantine validators (|Byzantine| < |Validators| / 5)
    Quorum          \* 80% supermajority

Validators == Honest \cup Byzantine
Nodes == {"G", "A1", "A2", "B1"}

ASSUME
    /\ Honest \cap Byzantine = {}
    /\ 2 * Quorum > Cardinality(Validators) + Cardinality(Byzantine)

\* Ancestor relation on the ledger tree.
IsAncestor(anc, desc) ==
    \/ anc = desc
    \/ anc = "G"
    \/ (anc = "A1" /\ desc = "A2")

VARIABLES
    tip,            \* tip[v] \in Nodes (latest ledger validated by honest validator v)
    byzVotes        \* byzVotes[b] \in SUBSET Nodes (arbitrary Byzantine validations)

vars == <<tip, byzVotes>>

TypeOK ==
    /\ tip \in [Honest -> Nodes]
    /\ byzVotes \in [Byzantine -> SUBSET Nodes]

Init ==
    /\ tip = [v \in Honest |-> "G"]
    /\ byzVotes = [b \in Byzantine |-> {}]

\* Branch support for node `n`: count of validators whose validated tip descends from `n`.
BranchSupport(n) ==
    Cardinality({v \in Honest : IsAncestor(n, tip[v])})
    + Cardinality({b \in Byzantine : \E d \in byzVotes[b] : IsAncestor(n, d)})

\* Honest validator advances from G -> A1, G -> B1, or A1 -> A2 (monotonic tip progression).
HonestAdvance(v, nextNode) ==
    /\ nextNode \in Nodes
    /\ nextNode # tip[v]
    /\ IsAncestor(tip[v], nextNode)
    /\ tip' = [tip EXCEPT ![v] = nextNode]
    /\ UNCHANGED byzVotes

\* Byzantine validator may add any node to its validated set.
ByzantineAdd(b, n) ==
    /\ b \in Byzantine
    /\ n \in Nodes
    /\ n \notin byzVotes[b]
    /\ byzVotes' = [byzVotes EXCEPT ![b] = @ \cup {n}]
    /\ UNCHANGED tip

Next ==
    \/ \E v \in Honest, n \in Nodes : HonestAdvance(v, n)
    \/ \E b \in Byzantine, n \in Nodes : ByzantineAdd(b, n)

Spec == Init /\ [][Next]_vars

\* SAFETY 1: Conflicting forks A1 and B1 can NEVER both reach 80% Quorum.
NoSplitQuorum ==
    ~(BranchSupport("A1") >= Quorum /\ BranchSupport("B1") >= Quorum)

\* SAFETY 2: Once a branch reaches Quorum, its branch support strictly exceeds the conflicting branch.
QuorumImpliesPreferred ==
    /\ (BranchSupport("A1") >= Quorum => BranchSupport("A1") > BranchSupport("B1"))
    /\ (BranchSupport("B1") >= Quorum => BranchSupport("B1") > BranchSupport("A1"))

=============================================================================
