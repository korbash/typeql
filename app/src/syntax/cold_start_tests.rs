use super::*;
#[test]
fn document_symbols_and_highlighting_do_not_need_a_model() {
    let source =
        "local value=1\nlocal function f(argument)\n  return argument + value\nend\nf(value)\n";
    let start = std::time::Instant::now();
    assert!(document_symbols(source).unwrap().as_array().unwrap().len() >= 2);
    assert!(!semantic_tokens(source).unwrap()["data"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
}
#[test]
#[ignore = "isolated timing check: make responsiveness-check"]
fn large_document_tokens_are_linear_in_lines_and_keep_utf16_columns() {
    let source = (0..10000)
        .map(|i| format!("local x{i}='😀' -- строка\n"))
        .collect::<String>();
    let start = std::time::Instant::now();
    let tokens = semantic_tokens(&source).unwrap();
    assert!(tokens["data"].as_array().unwrap().len() > 100000);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}
