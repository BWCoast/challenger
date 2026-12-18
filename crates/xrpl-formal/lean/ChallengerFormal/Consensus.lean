/-!
# Challenger XRPL Consensus Formal Verification (`xrpl-consensus`)

Machine-checked Lean 4 proofs for Challenger's RCPA consensus quorum math,
Byzantine fault tolerance safety (`f < n/5`), Negative UNL quorum adjustment,
and consensus phase lifecycle (`Open -> Establish -> Processing -> Accepted`).

Mirrors the exact formulas in:
- `crates/xrpl-consensus/src/validation.rs` (`calculate_quorum`)
- `crates/xrpl-consensus/src/engine.rs` (`PhaseState`, `ConsensusPhase`)
-/

namespace ChallengerFormal.Consensus

/-! ## 1. Finite Validator Set Cardinality Helpers -/

/-- Exact cardinality of a predicate `S : Fin n → Bool` over `n` validators. -/
def countFin : {n : Nat} → (Fin n → Bool) → Nat
  | 0, _ => 0
  | n + 1, S =>
    (if S 0 then 1 else 0) +
    countFin (fun i : Fin n => S i.succ)

/-- Cardinality of any subset of `Fin n` is at most `n`. -/
theorem countFin_le : ∀ {n : Nat} (S : Fin n → Bool), countFin S ≤ n
  | 0, _ => Nat.le_refl 0
  | n + 1, S => by
    simp only [countFin]
    have h := countFin_le (fun i : Fin n => S i.succ)
    cases h0 : S 0 <;> simp <;> omega

/-- Subset monotonicity of `countFin`. -/
theorem countFin_mono : ∀ {n : Nat} (S T : Fin n → Bool),
    (∀ i, S i = true → T i = true) → countFin S ≤ countFin T
  | 0, _, _, _ => Nat.le_refl 0
  | n + 1, S, T, hsub => by
    simp only [countFin]
    have h0 := hsub 0
    have hrec := countFin_mono (fun i : Fin n => S i.succ) (fun i : Fin n => T i.succ)
      (fun i hi => hsub i.succ hi)
    cases hS : S 0 <;> cases hT : T 0 <;> simp
    · omega
    · omega
    · exfalso; have := h0 hS; rw [hT] at this; cases this
    · omega

/-- Inclusion-exclusion principle for two validator subsets over `Fin n`. -/
theorem countFin_union_inter : ∀ {n : Nat} (S T : Fin n → Bool),
    countFin (fun i => S i || T i) + countFin (fun i => S i && T i) =
      countFin S + countFin T
  | 0, _, _ => rfl
  | n + 1, S, T => by
    simp only [countFin]
    have hrec := countFin_union_inter (fun i : Fin n => S i.succ) (fun i : Fin n => T i.succ)
    by_cases hS : S 0 = true <;> by_cases hT : T 0 = true <;> simp [hS, hT] <;> omega

/-- Complement identity: `|S| + |¬S| = n`. -/
theorem countFin_compl : ∀ {n : Nat} (S : Fin n → Bool),
    countFin S + countFin (fun i => !S i) = n
  | 0, _ => rfl
  | n + 1, S => by
    simp only [countFin]
    have hrec := countFin_compl (fun i : Fin n => S i.succ)
    by_cases hS : S 0 = true <;> simp [hS] <;> omega

/-- If `countFin S > 0`, then there exists a validator `v` in `S`. -/
theorem exists_of_countFin_pos : ∀ {n : Nat} {S : Fin n → Bool},
    countFin S > 0 → ∃ v : Fin n, S v = true
  | 0, _, h => by simp [countFin] at h
  | n + 1, S, h => by
    simp only [countFin] at h
    cases h0 : S 0
    · simp [h0] at h
      obtain ⟨v, hv⟩ := exists_of_countFin_pos h
      exact ⟨v.succ, hv⟩
    · exact ⟨0, h0⟩

/-- If `|S| > |T|`, there exists a validator in `S` that is not in `T`. -/
theorem exists_in_diff_of_countFin_gt {n : Nat} {S T : Fin n → Bool}
    (hgt : countFin S > countFin T) :
    ∃ v : Fin n, S v = true ∧ T v = false := by
  have hpos : countFin (fun i => S i && !T i) > 0 := by
    have hsplit : ∀ {m : Nat} (A B : Fin m → Bool),
        countFin A = countFin (fun i => A i && B i) + countFin (fun i => A i && !B i) := by
      intro m
      induction m with
      | zero => intro _ _; rfl
      | succ k ih =>
        intro A B
        simp only [countFin]
        have hr := ih (fun i => A i.succ) (fun i => B i.succ)
        by_cases hA : A 0 = true <;> by_cases hB : B 0 = true <;> simp [hA, hB] <;> omega
    have hS := hsplit S T
    have hle : countFin (fun i => S i && T i) ≤ countFin T :=
      countFin_mono _ _ (fun i hi => by
        cases hTi : T i
        · simp [hTi] at hi
        · rfl)
    omega
  obtain ⟨v, hv⟩ := exists_of_countFin_pos hpos
  cases hSv : S v <;> cases hTv : T v <;> simp [hSv, hTv] at hv
  exact ⟨v, hSv, hTv⟩

/-! ## 2. XRPL 80% / 60% Quorum Math & Equivalence to Rust `calculate_quorum` -/

/-- Mathematical 80% quorum: `ceil(4 * n / 5)`. -/
def quorum80 (n : Nat) : Nat := (4 * n + 4) / 5

/-- Mathematical 60% quorum floor: `ceil(3 * n / 5)`. -/
def quorum60 (n : Nat) : Nat := (3 * n + 4) / 5

/-- Exact Rust expression in `crates/xrpl-consensus/src/validation.rs`:
    `(effective_unl_size * 80 + 99) / 100`. -/
def rustQuorum80 (n : Nat) : Nat := (n * 80 + 99) / 100

/-- Exact Rust expression in `crates/xrpl-consensus/src/validation.rs`:
    `(unl_size * 60 + 99) / 100`. -/
def rustQuorum60 (n : Nat) : Nat := (n * 60 + 99) / 100

/-- Exact Rust `calculate_quorum(unl_size, effective_unl_size)` from `validation.rs`. -/
def calculateQuorum (unlSize effUnlSize : Nat) : Nat :=
  if unlSize == 0 then 0
  else
    let eff := rustQuorum80 effUnlSize
    let absMin := rustQuorum60 unlSize
    let q := max eff absMin
    if q == 0 then 1 else q

/-- Challenger's `(n * 80 + 99) / 100` is algebraically identical to `ceil(4n / 5)`. -/
theorem rustQuorum80_eq_quorum80 (n : Nat) : rustQuorum80 n = quorum80 n := by
  unfold rustQuorum80 quorum80
  omega

/-- Challenger's `(n * 60 + 99) / 100` is algebraically identical to `ceil(3n / 5)`. -/
theorem rustQuorum60_eq_quorum60 (n : Nat) : rustQuorum60 n = quorum60 n := by
  unfold rustQuorum60 quorum60
  omega

/-- `quorum80 n` satisfies `5 * quorum80 n ≥ 4 * n`. -/
theorem quorum80_mul_five_ge (n : Nat) : 5 * quorum80 n ≥ 4 * n := by
  unfold quorum80
  omega

/-- `quorum60 n` satisfies `5 * quorum60 n ≥ 3 * n`. -/
theorem quorum60_mul_five_ge (n : Nat) : 5 * quorum60 n ≥ 3 * n := by
  unfold quorum60
  omega

/-- `quorum80 n ≤ n` for all `n`. -/
theorem quorum80_le_n (n : Nat) : quorum80 n ≤ n := by
  unfold quorum80
  omega

/-- `quorum80` is monotonically non-decreasing. -/
theorem quorum80_mono {m n : Nat} (h : m ≤ n) : quorum80 m ≤ quorum80 n := by
  unfold quorum80
  omega

/-! ## 3. Quorum Intersection & Byzantine Safety (`f < n / 5`) -/

/-- **Quorum Intersection Theorem**:
    For any UNL of size `n > 0` with Byzantine fault bound `f` satisfying `5 * f < n`
    (i.e. `f < n / 5`, strictly less than 20% Byzantine validators), any two 80%-quorum
    sets `Q1, Q2` intersect in strictly more than `f` validators (in fact, at least `3n/5`). -/
theorem quorum_intersection_gt_byzantine {n f : Nat}
    (_hn : n > 0) (hf : 5 * f < n)
    (Q1 Q2 : Fin n → Bool)
    (hQ1 : countFin Q1 ≥ quorum80 n)
    (hQ2 : countFin Q2 ≥ quorum80 n) :
    countFin (fun v => Q1 v && Q2 v) > f := by
  have hUI := countFin_union_inter Q1 Q2
  have hUle := countFin_le (fun v => Q1 v || Q2 v)
  have h1 := quorum80_mul_five_ge n
  omega

/-- **Honest Intersection Witness**:
    Under `f < n / 5` Byzantine validators (`|B| ≤ f`), any two 80% quorums share at
    least one honest validator (`B v = false`). -/
theorem quorum_intersection_has_honest {n f : Nat}
    (hn : n > 0) (hf : 5 * f < n)
    (B Q1 Q2 : Fin n → Bool)
    (hB : countFin B ≤ f)
    (hQ1 : countFin Q1 ≥ quorum80 n)
    (hQ2 : countFin Q2 ≥ quorum80 n) :
    ∃ v : Fin n, Q1 v = true ∧ Q2 v = true ∧ B v = false := by
  have hinter := quorum_intersection_gt_byzantine hn hf Q1 Q2 hQ1 hQ2
  have hgt : countFin (fun v => Q1 v && Q2 v) > countFin B := by omega
  obtain ⟨v, hv12, hvB⟩ := exists_in_diff_of_countFin_gt hgt
  cases h1 : Q1 v <;> cases h2 : Q2 v <;> simp [h1, h2] at hv12
  exact ⟨v, h1, h2, hvB⟩

/-- Abstract ledger hash identifier. -/
abbrev LedgerHash := Nat

/-- A ledger hash `h` achieves 80% UNL quorum under validation votes `voted`. -/
def hasQuorum80 (n : Nat) (voted : Fin n → LedgerHash → Bool) (h : LedgerHash) : Prop :=
  countFin (fun v => voted v h) ≥ quorum80 n

/-- Honest validators (those not in Byzantine set `B`) never validate two distinct
    ledger hashes at the same ledger sequence. -/
def HonestNonEquivocation {n : Nat} (B : Fin n → Bool)
    (voted : Fin n → LedgerHash → Bool) : Prop :=
  ∀ v h1 h2, B v = false → voted v h1 = true → voted v h2 = true → h1 = h2

/-- **No-Conflicting-Finality (Safety) Theorem**:
    Under `< 20%` Byzantine validators (`5 * f < n`, `|B| ≤ f`), if honest validators
    do not equivocate, two distinct ledger hashes cannot both achieve 80% UNL quorum
    in the same ledger sequence. -/
theorem no_conflicting_finality {n f : Nat}
    (hn : n > 0) (hf : 5 * f < n)
    (B : Fin n → Bool) (hB : countFin B ≤ f)
    (voted : Fin n → LedgerHash → Bool)
    (hhonest : HonestNonEquivocation B voted)
    {h1 h2 : LedgerHash}
    (hq1 : hasQuorum80 n voted h1)
    (hq2 : hasQuorum80 n voted h2) :
    h1 = h2 := by
  obtain ⟨v, hv1, hv2, hvHonest⟩ :=
    quorum_intersection_has_honest hn hf B (fun i => voted i h1) (fun i => voted i h2) hB hq1 hq2
  exact hhonest v h1 h2 hvHonest hv1 hv2

/-! ## 4. Negative UNL Quorum Adjustment & Safety -/

/-- Effective UNL size when `d` validators are disabled on the Negative UNL. -/
def effectiveUnlSize (n d : Nat) : Nat := n - d

/-- `calculateQuorum` is always at least the 60% absolute UNL floor for `n > 0`. -/
theorem calculateQuorum_ge_quorum60 {n d : Nat} (hn : n > 0) :
    calculateQuorum n (effectiveUnlSize n d) ≥ quorum60 n := by
  unfold calculateQuorum effectiveUnlSize
  have hne : (n == 0) = false := by cases n with | zero => omega | succ _ => rfl
  simp only [hne, Bool.false_eq_true, ↓reduceIte, rustQuorum80_eq_quorum80, rustQuorum60_eq_quorum60]
  split
  · have h60 : quorum60 n ≥ 1 := by unfold quorum60; omega
    rename_i hzero
    have : max (quorum80 (n - d)) (quorum60 n) = 0 := by
      cases hmax : max (quorum80 (n - d)) (quorum60 n) with
      | zero => rfl
      | succ k => simp [hmax] at hzero
    omega
  · exact Nat.le_max_right _ _

/-- `calculateQuorum` is always at least 80% of the effective UNL size for `n > 0`. -/
theorem calculateQuorum_ge_eff_quorum80 {n d : Nat} (hn : n > 0) :
    calculateQuorum n (effectiveUnlSize n d) ≥ quorum80 (effectiveUnlSize n d) := by
  unfold calculateQuorum effectiveUnlSize
  have hne : (n == 0) = false := by cases n with | zero => omega | succ _ => rfl
  simp only [hne, Bool.false_eq_true, ↓reduceIte, rustQuorum80_eq_quorum80, rustQuorum60_eq_quorum60]
  split
  · rename_i hzero
    have : max (quorum80 (n - d)) (quorum60 n) = 0 := by
      cases hmax : max (quorum80 (n - d)) (quorum60 n) with
      | zero => rfl
      | succ k => simp [hmax] at hzero
    omega
  · exact Nat.le_max_left _ _

/-- **Negative UNL Quorum Monotonicity**:
    Disabling fewer validators (`d1 ≤ d2`, i.e., larger effective UNL `n - d1 ≥ n - d2`)
    monotonically increases (or preserves) `calculateQuorum`. -/
theorem calculateQuorum_negative_unl_mono {n d1 d2 : Nat} (hd : d1 ≤ d2) :
    calculateQuorum n (effectiveUnlSize n d2) ≤ calculateQuorum n (effectiveUnlSize n d1) := by
  unfold calculateQuorum effectiveUnlSize
  cases n with
  | zero => simp
  | succ m =>
    simp only [Nat.succ_ne_zero, beq_iff_eq, ↓reduceIte,
      rustQuorum80_eq_quorum80, rustQuorum60_eq_quorum60]
    have hq : quorum80 (m + 1 - d2) ≤ quorum80 (m + 1 - d1) :=
      quorum80_mono (by omega)
    have hmax : max (quorum80 (m + 1 - d2)) (quorum60 (m + 1)) ≤
                max (quorum80 (m + 1 - d1)) (quorum60 (m + 1)) := by omega
    have hpos : quorum60 (m + 1) ≥ 1 := by unfold quorum60; omega
    have hne1 : max (quorum80 (m + 1 - d2)) (quorum60 (m + 1)) ≠ 0 := by omega
    have hne2 : max (quorum80 (m + 1 - d1)) (quorum60 (m + 1)) ≠ 0 := by omega
    simp [hne1, hne2, hmax]

/-- **Negative UNL Quorum Intersection Theorem**:
    Even when `d` validators are disabled on the Negative UNL, the 60% absolute floor
    in `calculateQuorum` guarantees that any two Negative-UNL-adjusted quorums `Q1, Q2`
    intersect in strictly more than `f` validators whenever `5 * f < n`. -/
theorem negative_unl_quorum_intersection {n d f : Nat}
    (hn : n > 0) (hf : 5 * f < n)
    (Q1 Q2 : Fin n → Bool)
    (hQ1 : countFin Q1 ≥ calculateQuorum n (effectiveUnlSize n d))
    (hQ2 : countFin Q2 ≥ calculateQuorum n (effectiveUnlSize n d)) :
    countFin (fun v => Q1 v && Q2 v) > f := by
  have hfloor := calculateQuorum_ge_quorum60 (n := n) (d := d) hn
  have hUI := countFin_union_inter Q1 Q2
  have hUle := countFin_le (fun v => Q1 v || Q2 v)
  have h60 := quorum60_mul_five_ge n
  omega

/-- **Negative UNL Bounded-Disabled Active Intersection**:
    When `d ≤ n / 4` (XRPL's 25% Negative UNL cap) and quorums `Q1, Q2` are drawn
    solely from active (non-disabled) validators disjoint from `D` (`|D| = d`),
    their intersection satisfies `5 * |Q1 ∩ Q2| ≥ 3 * (n - d)`. -/
theorem negative_unl_active_intersection_bound {n d : Nat}
    (hn : n > 0) (_hd : 4 * d ≤ n)
    (D Q1 Q2 : Fin n → Bool)
    (hD : countFin D = d)
    (hDisj1 : ∀ v, D v = true → Q1 v = false)
    (hDisj2 : ∀ v, D v = true → Q2 v = false)
    (hQ1 : countFin Q1 ≥ calculateQuorum n (effectiveUnlSize n d))
    (hQ2 : countFin Q2 ≥ calculateQuorum n (effectiveUnlSize n d)) :
    5 * countFin (fun v => Q1 v && Q2 v) ≥ 3 * (n - d) := by
  have heff := calculateQuorum_ge_eff_quorum80 (n := n) (d := d) hn
  have h80 := quorum80_mul_five_ge (n - d)
  have hUI := countFin_union_inter Q1 Q2
  have hUsub : countFin (fun v => Q1 v || Q2 v) ≤ countFin (fun v => !D v) :=
    countFin_mono _ _ (fun v hv => by
      cases hDv : D v
      · rfl
      · exfalso
        rw [hDisj1 v hDv, hDisj2 v hDv] at hv
        cases hv)
  have hcompl := countFin_compl D
  unfold effectiveUnlSize at heff hQ1 hQ2
  omega

/-- **Negative UNL No-Conflicting-Finality Theorem**:
    Even with Negative UNL active (`calculateQuorum n (n - d)`), under `< 20%`
    Byzantine validators and honest non-equivocation, two distinct ledger hashes
    cannot both achieve validation quorum. -/
theorem negative_unl_no_conflicting_finality {n d f : Nat}
    (hn : n > 0) (hf : 5 * f < n)
    (B : Fin n → Bool) (hB : countFin B ≤ f)
    (voted : Fin n → LedgerHash → Bool)
    (hhonest : HonestNonEquivocation B voted)
    {h1 h2 : LedgerHash}
    (hq1 : countFin (fun v => voted v h1) ≥ calculateQuorum n (effectiveUnlSize n d))
    (hq2 : countFin (fun v => voted v h2) ≥ calculateQuorum n (effectiveUnlSize n d)) :
    h1 = h2 := by
  have hinter := negative_unl_quorum_intersection hn hf
    (fun v => voted v h1) (fun v => voted v h2) hq1 hq2
  have hgt : countFin (fun v => voted v h1 && voted v h2) > countFin B := by omega
  obtain ⟨v, hv12, hvB⟩ := exists_in_diff_of_countFin_gt hgt
  cases h1v : voted v h1 <;> cases h2v : voted v h2 <;> simp [h1v, h2v] at hv12
  exact hhonest v h1 h2 hvB h1v h2v

/-! ## 5. Consensus Phase Lifecycle (`Open -> Establish -> Processing -> Accepted`) -/

/-- Consensus phases within a single ledger round (mirrors `ConsensusPhase` in `engine.rs`). -/
inductive ConsensusPhase where
  | open
  | establish
  | processing
  | accepted
  deriving DecidableEq, Repr

/-- Monotonic rank of each consensus phase. -/
def phaseRank : ConsensusPhase → Nat
  | .open       => 0
  | .establish  => 1
  | .processing => 2
  | .accepted   => 3

/-- Per-round consensus lifecycle state tracking phase and accepted ledger hash. -/
structure RoundLifecycle where
  phase : ConsensusPhase
  acceptedHash : Option LedgerHash
  deriving DecidableEq, Repr

/-- Single-step valid phase transitions within a consensus round. -/
inductive PhaseStep : RoundLifecycle → RoundLifecycle → Prop where
  | closeLedger :
      PhaseStep ⟨.open, none⟩ ⟨.establish, none⟩
  | avalancheStep :
      PhaseStep ⟨.establish, none⟩ ⟨.establish, none⟩
  | startProcessing :
      PhaseStep ⟨.establish, none⟩ ⟨.processing, none⟩
  | acceptLedger (h : LedgerHash) :
      PhaseStep ⟨.processing, none⟩ ⟨.accepted, some h⟩
  | acceptDirect (h : LedgerHash) :
      PhaseStep ⟨.establish, none⟩ ⟨.accepted, some h⟩
  | stayAccepted (h : LedgerHash) :
      PhaseStep ⟨.accepted, some h⟩ ⟨.accepted, some h⟩

/-- Reflexive-transitive closure of `PhaseStep`. -/
inductive PhaseStepStar : RoundLifecycle → RoundLifecycle → Prop where
  | refl (s : RoundLifecycle) : PhaseStepStar s s
  | step {s1 s2 s3 : RoundLifecycle} :
      PhaseStep s1 s2 → PhaseStepStar s2 s3 → PhaseStepStar s1 s3

/-- Every valid single-step transition is monotonically non-decreasing in phase rank. -/
theorem phaseStep_monotone {s1 s2 : RoundLifecycle} (h : PhaseStep s1 s2) :
    phaseRank s1.phase ≤ phaseRank s2.phase := by
  cases h <;> simp [phaseRank]

/-- **Consensus Phase Monotonicity Theorem**:
    Across any finite sequence of valid consensus transitions within a round,
    the phase progresses monotonically (`Open -> Establish -> Processing -> Accepted`). -/
theorem phaseStepStar_monotone {s1 s2 : RoundLifecycle} (h : PhaseStepStar s1 s2) :
    phaseRank s1.phase ≤ phaseRank s2.phase := by
  induction h with
  | refl _ => exact Nat.le_refl _
  | step h1 _ ih => exact Nat.le_trans (phaseStep_monotone h1) ih

/-- **No Re-Validation of Conflicting Hashes Once Accepted**:
    Once a round reaches `Accepted` with ledger hash `h`, every reachable subsequent
    state in that round remains `Accepted` with the exact same hash `h`. -/
theorem accepted_hash_immutable {s1 s2 : RoundLifecycle} {h : LedgerHash}
    (hacc : s1 = ⟨.accepted, some h⟩)
    (hsteps : PhaseStepStar s1 s2) :
    s2 = ⟨.accepted, some h⟩ := by
  induction hsteps with
  | refl _ => exact hacc
  | step hstep _ ih =>
    subst hacc
    cases hstep
    exact ih rfl

/-- Corollary: A round that accepted `h1` can never transition to accepting a
    conflicting hash `h2 ≠ h1`. -/
theorem no_conflicting_revalidation {h1 h2 : LedgerHash}
    (hsteps : PhaseStepStar ⟨.accepted, some h1⟩ ⟨.accepted, some h2⟩) :
    h1 = h2 := by
  have heq := accepted_hash_immutable rfl hsteps
  cases heq
  rfl

end ChallengerFormal.Consensus
