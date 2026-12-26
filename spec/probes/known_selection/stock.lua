local s = tq.use("known_selection")
local E = s.Event
-- A priced stock found by the two named components of its key.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.shop = E.stock.id.key.shop
out.sku = E.stock.id.key.sku
out.price = E.stock.price
return out
