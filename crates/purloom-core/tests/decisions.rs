const DECISIONS: &str = include_str!("../../../docs/decisions.md");

fn section(heading: &str) -> &str {
    DECISIONS
        .split_once(heading)
        .unwrap_or_else(|| panic!("missing decision: {heading}"))
        .1
        .split("\n## ")
        .next()
        .unwrap()
}

fn requires(heading: &str, terms: &[&str]) {
    let decision = section(heading);
    for term in terms {
        assert!(decision.contains(term), "{heading} must cover {term}");
    }
}

#[test]
fn inverse_command_decision_records_exact_and_atomic_restoration() {
    requires(
        "## Inverse-carrying commands",
        &[
            "Applied",
            "inverse",
            "restore_clip",
            "identifier",
            "atomic",
            "reverse order",
        ],
    );
}

#[test]
fn identifier_decision_records_persistent_allocator_and_byte_exception() {
    requires(
        "## Identifier allocation during undo",
        &[
            "never reused",
            "next_id",
            "redo",
            "save_to_string",
            "byte comparison",
        ],
    );
}

#[test]
fn grouping_decision_records_drag_coalescing_and_group_navigation() {
    requires(
        "## Drag grouping and coalescing",
        &[
            "UI thread",
            "begin_group()",
            "end_group()",
            "empty group",
            "consecutive",
            "MoveClip",
            "same clip",
            "open group",
        ],
    );
}

#[test]
fn save_point_decision_records_identity_branching_and_eviction() {
    requires(
        "## Save-point dirty tracking",
        &[
            "unique",
            "mark_saved()",
            "is_dirty()",
            "Branching",
            "midpoint",
            "1000",
            "Oldest",
            "permanently dirty",
        ],
    );
}
