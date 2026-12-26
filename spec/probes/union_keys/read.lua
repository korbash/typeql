local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- The price of the current object an order names, through either family.
-- Order 5 names a deleted object and order 6 names nothing.
local out = Order:with_namespace(O)
out.n = Order.id.key[1]
out.price = Order.item.price
out.stock = Order.item:is(s.StockKey)
return out
