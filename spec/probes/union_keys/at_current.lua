local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- Every current object of either family with the quantity ordered of it.
local U = s.Shelf
local out = U:with_namespace(O)
out.stock = U:is(s.Stock)
out.shop = U:case{{U:is(s.Stock), s.Stock.id.key.shop}, {U:is(s.Part), s.Part.id.key.shop}}
out.sku = U:case{{U:is(s.Stock), s.Stock.id.key.sku}, {U:is(s.Part), s.Part.id.key.sku}}
out.cost = U.price
out.qty = Order.qty:sum{by = Order.item}:at(U)
out.orders = Order:count{by = Order.item}:at(U)
return out
