use super::*;

#[test]
fn a_name_matches_itself_before_another_spelling_of_it() {
    for (requested, candidate, rank) in [
        ("myProp", "myProp", Some(0)),
        ("my-prop", "my-prop", Some(0)),
        ("my-prop", "myProp", Some(1)),
        ("myProp", "my-prop", Some(1)),
        ("update:row-id", "update:rowId", Some(1)),
        ("title", "count", None),
        ("my-prop", "myFlag", None),
    ] {
        assert_eq!(
            name_match_rank(requested, candidate),
            rank,
            "{requested} {candidate}"
        );
    }
}

#[test]
fn the_lowest_rank_wins_and_then_the_earliest_span() {
    let span = |start: u32, end: u32| Span { start, end };
    let best = select_best_ranked_candidate([
        (1u8, span(4, 8), "case-fold"),
        (0u8, span(20, 24), "exact"),
    ]);
    assert_eq!(best, Some((0u8, span(20, 24), "exact")));
    let best =
        select_best_ranked_candidate([(1u8, span(20, 24), "later"), (1u8, span(4, 8), "earlier")]);
    assert_eq!(best, Some((1u8, span(4, 8), "earlier")));
    assert_eq!(
        select_best_ranked_candidate(Vec::<(u8, Span, ())>::new()),
        None
    );
}

#[test]
fn a_listener_prop_is_found_under_every_spelling_of_the_event() {
    assert_eq!(listener_prop_candidates("save"), ["onSave"]);
    assert_eq!(
        listener_prop_candidates("row-select"),
        ["onRow-select", "onRowSelect"]
    );
    assert_eq!(
        listener_prop_candidates("rowSelect"),
        ["onRowSelect", "onRow-select"]
    );
}
