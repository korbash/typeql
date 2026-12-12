//! Isolate process-wide memoization from the default, uncached unit tests.
use typeql_protocol::lua::{memo, returned_view_line, ParseWork, Tokens};

#[test]
fn token_requests_and_actual_runs_are_attributed_independently() {
    memo::enable();
    let first = ParseWork::default();
    let second = ParseWork::default();
    let source = "return (";
    let _scope = first.enter();
    assert!(Tokens::parse(source).is_none());
    {
        let _scope = second.enter();
        assert!(Tokens::parse(source).is_none());
        assert_eq!((second.token_requests(), second.parser_runs()), (1, 0));
        assert!(Tokens::recovering(source).is_some());
        assert!(Tokens::recovering(source).is_some());
        assert_eq!((second.token_requests(), second.parser_runs()), (3, 1));
    }
    assert_eq!(returned_view_line("return 1"), Some(1));
    assert_eq!((first.token_requests(), first.parser_runs()), (1, 1));
    assert_eq!((first.count(), second.count()), (2, 3));
}
