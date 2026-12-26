local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- A code declared injective on the union finds the object by family and key.
local U = s.Shelf:with_namespace(O)
U.code = s.Shelf:case{
  {s.Shelf:is(s.Stock), tq.tuple{kind = "stock", shop = s.Stock.id.key.shop, sku = s.Stock.id.key.sku}},
  {s.Shelf:is(s.Part), tq.tuple{kind = "part", shop = s.Part.id.key.shop, sku = s.Part.id.key.sku}}}
U.code:guarantee{inverse = true}
O.Ask = tq.dimension{key = tq.Integer}
local Ask = O.Ask:with_namespace(O)
Ask:declare("kind", tq.String)
Ask:declare("shop", tq.String)
Ask:declare("sku", tq.Integer)
local t = tq.catalog{schema = O.Ask, rows = {
  {ID = 1, KIND = "stock", SHOP = "east", SKU = 1},
  {ID = 2, KIND = "part", SHOP = "east", SKU = 1},
  {ID = 3, KIND = "stock", SHOP = "east", SKU = 2},
  {ID = 4, KIND = "part", SHOP = "north", SKU = 7},
  {ID = 5, KIND = "stock", SHOP = "north", SKU = 7}}}
t.ID = Ask.id.key[1]
t.KIND = Ask.kind
t.SHOP = Ask.shop
t.SKU = Ask.sku
O.ASKS = t
local found = U.code:inverse(tq.tuple{kind = Ask.kind, shop = Ask.shop, sku = Ask.sku})
local out = O.Ask:with_namespace(tq.file_namespace("report"))
out.n = Ask.id.key[1]
out.cost = found.price
out.stock = found:is(s.Stock)
return out
