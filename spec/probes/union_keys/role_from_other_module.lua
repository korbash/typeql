-- A named role of a composite key read through a reference that another
-- module declares.
local s = tq.use("union_keys")
local O = tq.file_namespace("output")
tq.use(O)
tq.set_default_namespace(O)
O.Audit = tq.dimension{key = tq.Integer}
local Audit = O.Audit
Audit:declare("ref", s.StockKey | nil)
local r = tq.catalog{schema = Audit, rows = {{ID = 1, SHOP = "east", SKU = 1}, {ID = 2}}}
r.ID = Audit.id.key[1]
r.SHOP = Audit.ref.id.key.shop
r.SKU = Audit.ref.id.key.sku
O.AUDITS = r
local out = Audit:with_namespace(tq.file_namespace("report"))
out.n = Audit.id.key[1]
out.price = Audit.ref.price
return out
