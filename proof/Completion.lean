def complete (expected observed : List Nat) : Prop :=
  expected ≠ [] ∧ expected = observed

theorem exact_coverage {xs ys : List Nat} (h : complete xs ys) :
    ys ≠ [] ∧ xs.length = ys.length := by
  obtain ⟨hne, rfl⟩ := h
  exact ⟨hne, rfl⟩

theorem reject_partial {xs ys : List Nat} (shorter : ys.length < xs.length) :
    ¬ complete xs ys := by
  intro h
  exact (Nat.ne_of_lt shorter) (exact_coverage h).2.symm

theorem reject_changed_status {xs ys : List Nat} (i : Nat)
    (changed : xs[i]? ≠ ys[i]?) : ¬ complete xs ys := by
  rintro ⟨_, rfl⟩
  exact changed rfl

theorem reject_empty (ys : List Nat) : ¬ complete [] ys := by
  intro h
  exact h.1 rfl

def reviewedRun (approved start finish : String) (checks : List Bool) : Prop :=
  approved = start ∧ start = finish ∧ checks ≠ [] ∧ ∀ c ∈ checks, c = true

theorem reject_policy_drift {a s f : String} {checks : List Bool} (drift : a ≠ f) :
    ¬ reviewedRun a s f checks := by
  intro h
  exact drift (h.1.trans h.2.1)

theorem reject_failed_check {a s f : String} {checks : List Bool} (failed : false ∈ checks) :
    ¬ reviewedRun a s f checks := by
  intro h
  exact Bool.false_ne_true (h.2.2.2 false failed)

def admitTool (reviewed active : String) (allowed : List (List String))
    (request : List String) (violations : List String) : Prop :=
  reviewed = active ∧ request ∈ allowed ∧ violations = []

theorem reject_unlisted_tool {r a : String} {grants : List (List String)}
    {req violations : List String} (missing : req ∉ grants) :
    ¬ admitTool r a grants req violations := by
  intro h
  exact missing h.2.1

theorem deny_overrides_grant {r a : String} {grants : List (List String)}
    {req : List String} {v : String} {vs : List String} :
    ¬ admitTool r a grants req (v :: vs) := by
  intro h
  exact List.cons_ne_nil _ _ h.2.2

def sessionComplete (verified : Bool) (tested finalState : String)
    (turns calls turnLimit callLimit : Nat) : Prop :=
  verified = true ∧ tested = finalState ∧ turns ≤ turnLimit ∧ calls ≤ callLimit

theorem reject_stale_verification {v : Bool} {s f : String} {t c mt mc : Nat}
    (changed : s ≠ f) : ¬ sessionComplete v s f t c mt mc := by
  intro h
  exact changed h.2.1

theorem reject_excess_calls {v : Bool} {s f : String} {t c mt mc : Nat}
    (over : mc < c) : ¬ sessionComplete v s f t c mt mc := by
  intro h
  exact Nat.not_le_of_gt over h.2.2.2

inductive GateResult where
  | passed | failed | missing | incomparable

def releaseReady (gates : List GateResult) : Prop :=
  gates ≠ [] ∧ ∀ g ∈ gates, g = GateResult.passed

theorem unresolved_gate_blocks_release {gates : List GateResult} {g : GateResult}
    (required : g ∈ gates) (unresolved : g ≠ GateResult.passed) :
    ¬ releaseReady gates := by
  intro h
  exact unresolved (h.2 g required)

theorem aggregate_cannot_erase_failure (others : List GateResult) :
    ¬ releaseReady (GateResult.passed :: GateResult.failed :: others) := by
  apply unresolved_gate_blocks_release (g := GateResult.failed)
  · simp
  · intro h
    contradiction

def enforceLearned (existing learned : Prop) : Prop := existing ∧ learned

theorem learned_rules_only_restrict {existing learned : Prop}
    (allowed : enforceLearned existing learned) : existing := allowed.1

theorem correcting_prose_cannot_clear_a_gate {gates : List GateResult}
    (failed : GateResult.failed ∈ gates) (corrected : Prop) :
    ¬ enforceLearned (releaseReady gates) corrected := by
  intro allowed
  exact unresolved_gate_blocks_release failed (by intro h; contradiction) allowed.1
