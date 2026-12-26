local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- The full ID of the named object keeps its family beside the key.
local out = Order:with_namespace(O)
out.n = Order.id.key[1]
out.item = Order.item
out.state = Order.item.latest
return out
