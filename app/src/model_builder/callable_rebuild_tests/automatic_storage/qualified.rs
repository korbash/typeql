use super::*;

#[test]
fn same_spelling_in_another_namespace_does_not_supply_a_missing_property() {
    let schema = format!(
        "{SCHEMA}\n{}",
        r#"
local discount = n.Deal:with_namespace(tq.namespace('discounts'))
discount.identifier = d.id.key[1]
discount:declare('amount', tq.Integer)
"#
    );
    let storage = r#"
local n = tq.use('sales')
local t = n.Deal:materialized_as{database='fixture', table='PRICES'}
t.DEAL_KEY = t.id.key[1]
t.PRICE = t.amount
tq.namespace('warehouse').Prices = t
"#;
    let mut p = project(&schema, storage);
    let prices = Reader::open(&mut p);
    let data = "
        CREATE TABLE fixture.PRICES(DEAL_KEY INTEGER, PRICE INTEGER, REBATE INTEGER);
        INSERT INTO fixture.PRICES VALUES (1,70,3),(2,40,9);";
    let read = |reader: &Reader, namespace| {
        rows(&reader.compile(namespace, None).unwrap(), "amount", data)
    };
    let expected = vec![(1, Some(70)), (2, Some(40))];
    assert_eq!(read(&prices, "sales"), expected);
    prices.unavailable("discounts", None);

    let both = format!(
        "tq.use('discounts', {{only={{'amount'}}, prefix='raw_'}})\n{}",
        storage.replace(
            "t.PRICE = t.amount",
            "t.PRICE = t.amount\nt.REBATE = t.raw_amount"
        )
    );
    p.write("storage.lua", Some(&both));
    let current = Reader::open(&mut p);
    assert_eq!(
        read(&current, "discounts"),
        vec![(1, Some(3)), (2, Some(9))]
    );
    assert_eq!(read(&current, "sales"), expected);
    prices.unavailable("discounts", None);
}
