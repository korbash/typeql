local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- Whether the named object is a current one of either family.
local out = Order:with_namespace(O)
out.n = Order.id.key[1]
out.live = Order.item:is(s.Shelf)
return out
