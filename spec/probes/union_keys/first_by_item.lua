local s = tq.use("union_keys")
local Order = s.Order
-- The first order of the same object and the position of the order among
-- the orders of that object.
local out = Order:with_namespace(tq.file_namespace("output"))
out.n = Order.id.key[1]
out.first = Order.qty:first{by = Order.item, order_by = Order.id.key[1]}:at(Order.item)
out.rank = Order.id.key[1]:row_number{partition_by = Order.item, order_by = Order.id.key[1]}
return out
