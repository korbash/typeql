//! Shared input contract for the refresh acceptance test and benchmark.

pub fn model() -> String {
    model_from("```lua history\n")
}

pub fn model_from(marker: &str) -> String {
    let source = include_str!("../../../docs/materialization-refresh.md");
    let mut fragments = source
        .split(marker)
        .skip(1)
        .map(|block| block.split_once("```").expect("closed Lua example").0);
    let inputs = fragments.next().expect("documented refresh inputs");
    let totals = fragments.next().expect("documented derived table");
    format!("{inputs}\n{totals}")
}
