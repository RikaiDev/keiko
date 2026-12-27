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
