-- One reference to either family stored by a discriminator and the two key
-- components that the families share.
local s = tq.use("union_keys")
local O = tq.file_namespace("output")
s.Item = tq.one_of{s.StockKey, s.PartKey}
local Item = s.Item:with_namespace(O)
Item.shop = s.Item:case{{s.Item:is(s.StockKey), s.StockKey.id.key.shop}, {s.Item:is(s.PartKey), s.PartKey.id.key.shop}}
Item.sku = s.Item:case{{s.Item:is(s.StockKey), s.StockKey.id.key.sku}, {s.Item:is(s.PartKey), s.PartKey.id.key.sku}}
O.Move = tq.dimension{key = tq.Integer}
local Move = O.Move:with_namespace(O)
Move:declare("item", s.Item | nil)
local t = tq.catalog{schema = O.Move, rows = {
  {ID = 1, KIND = "stock", SHOP = "east", SKU = 1},
  {ID = 2, KIND = "part", SHOP = "east", SKU = 1},
  {ID = 3, KIND = "part", SHOP = "north", SKU = 7},
  {ID = 4}}}
t.ID = Move.id.key[1]
t.KIND = O.Move:case{{Move.item:is(s.StockKey), "stock"}, {Move.item:is(s.PartKey), "part"}}
t.SHOP = Move.item:with_namespace(O).shop
t.SKU = Move.item:with_namespace(O).sku
O.MOVES = t
local out = O.Move:with_namespace(tq.file_namespace("report"))
out.n = Move.id.key[1]
out.price = Move.item.price
out.stock = Move.item:is(s.StockKey)
return out
