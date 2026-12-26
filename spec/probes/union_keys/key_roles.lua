local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- Both families name the roles of their key alike.
local out = Order:with_namespace(O)
out.n = Order.id.key[1]
out.shop = Order.item.id.key.shop
out.sku = Order.item.id.key.sku
return out
