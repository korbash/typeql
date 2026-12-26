local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- Orders of one family whose object has a current price.
O.Priced = Order:filter(Order.item:is(s.PartKey):and_(Order.item.price:gt(100)))
local out = O.Priced:with_namespace(O)
out.n = Order.id.key[1]
out.price = Order.item.price
return out
