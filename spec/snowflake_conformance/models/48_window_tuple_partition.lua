local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {g = tq.String | nil, h = tq.String | nil}, {
  {ID = 1, G = "a", H = "x"}, {ID = 2, G = "a", H = "x"},
  {ID = 3, H = "x"}, {ID = 4, H = "x"},
  {ID = 5}, {ID = 6}})
local out = D:with_namespace(O)
out.id = d.id
out.rn = d.id:row_number{partition_by = tq.tuple(d.g, d.h), order_by = d.id}
out.prev = d.id:lag{partition_by = tq.tuple(d.g, d.h), order_by = d.id}
return out
