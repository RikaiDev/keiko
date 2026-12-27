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
