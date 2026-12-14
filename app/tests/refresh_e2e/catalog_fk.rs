//! An inline catalog has no physical consumer table. A breaking delivery
//! still needs exactly one consistent witness for the buyer's identity.
use super::{rows, Case, Deal};

pub(super) const MODEL: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.set_default_namespace(shop)
tq.use(shop)
shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("code", tq.String, {inverse = true})
local users = tq.catalog{schema = User, rows = {
    {ID = 7, CODE = "east"}, {ID = 8, CODE = "west"}
}}
users.ID = User.id
users.CODE = User.code
dwh.USERS = users
shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("version", tq.Integer)
Deal:declare("ingested_at", tq.Time)
Deal:declare("buyer", User)
Deal:declare("amount", tq.Number | nil)
Deal:declare("status", tq.String)
local deals = Deal:materialized_as{
    database = "dwh", table = "DEALS",
    changes = {input = {database = "raw", table = "DEALS"}},
}
deals.ID = Deal.id
deals.VERSION = Deal.version
deals.INGESTED_AT = Deal.ingested_at
deals.BUYER_ID = Deal.buyer.id
deals.AMOUNT = Deal.amount
deals.STATUS = Deal.status
dwh.DEALS = deals
"#;

#[test]
fn catalog_image_and_joint_identity_are_checked_before_publication() {
    // Reuse the text field of the delivery fixture for a second buyer key.
    let both_keys = MODEL.replace(
        "deals.STATUS = Deal.status",
        "deals.STATUS = Deal.buyer.code",
    );
    for (model, buyer) in [(MODEL, 99), (both_keys.as_str(), 8)] {
        let c = Case::new(model);
        let run = c.ingest(1, "snapshot", false, &[Deal(17, 7, None, "east")]);
        assert_eq!(run.plan.definition.catalogs.len(), 1);
        assert!(run.plan.check_reads.is_empty());
        let before = rows(&c.dwh, "SELECT * FROM DEALS");
        c.stage(2, &[Deal(17, buyer, None, "east")]);
        c.publish("DEALS", 2, "delta", true);
        let error = c.reject("DEALS", None);
        assert!(error.to_ascii_uppercase().contains("BUYER"), "{error}");
        assert_eq!(rows(&c.dwh, "SELECT * FROM DEALS"), before);
    }
}
