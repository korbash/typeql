local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- One group per named object: equal keys of the two families stay apart.
local I = Order.item:image{"item"}
I.orders = Order:count{by = Order.item}
I.qty = Order.qty:sum{by = Order.item}
return I
