-- A shared value is read as a grouping key and inside two aggregates.
local ns = tq.file_namespace("model")
ns.Sale = tq.dimension()
local s = ns.Sale:with_namespace(ns)
s:declare("id", tq.Integer, {inverse = true})
s:declare("region", tq.String)
s:declare("price", tq.Integer)
s:declare("qty", tq.Integer)
local t = tq.catalog{schema = ns.Sale, rows = {
  {ID = 1, REGION = " north", PRICE = 2, QTY = 3},
  {ID = 2, REGION = "north ", PRICE = 5, QTY = 1},
  {ID = 3, REGION = "south", PRICE = 4, QTY = 2},
}}
t.ID = s.id
t.REGION = s.region
t.PRICE = s.price
t.QTY = s.qty
ns.SALES = t
s:require_storage{from = {ns.SALES}}
local key = s.region:strip():upper()
local revenue = s.price * s.qty
local regions = key:image()
regions.revenue = revenue:sum{by = key}
regions.top = revenue:max{by = key}
return regions
