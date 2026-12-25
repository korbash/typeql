local s = tq.use("union_keys")
local Order = s.Order
local O = tq.file_namespace("output")
-- The named objects of each family enumerated apart and united.
local U = Order.stock:image() | Order.part:image()
local out = tq.Unit:with_namespace(O)
out.n = U:count{}
out.stock = Order.stock:image():count{}
out.part = Order.part:image():count{}
return out
