local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- Five objects are named: ("east", 1) of each family is counted apart.
local out = tq.Unit:with_namespace(O)
out.items = Order.item:image():count{}
out.uniq = Order.item:uniq()
out.priced = Order.item.price:count()
out.value = (Order.item.price * Order.qty):sum()
return out
