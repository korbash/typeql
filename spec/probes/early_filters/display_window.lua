-- Review O, F1: an explicit metric reads a window on facts of another
-- partition than the filtered rows.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Deal, d = base("Deal", tq.Integer, {g = tq.Integer | nil, h = tq.Integer, at = tq.Integer, paid = tq.Integer}, {
  {ID = 1, G = 1, H = 1, AT = 10, PAID = 0}, {ID = 2, G = 1, H = 2, AT = 20, PAID = 1},
  {ID = 3, G = 2, H = 1, AT = 15, PAID = 1}, {ID = 4, G = 2, H = 2, AT = 25, PAID = 0},
  {ID = 5, G = 3, H = 1, AT = 5, PAID = 1}, {ID = 6, G = 1, H = 1, AT = 30, PAID = 1},
  {ID = 7, H = 2, AT = 1, PAID = 1}})
d.rg = d.at:row_number{partition_by = d.g, order_by = d.at}
d.rh = d.at:row_number{partition_by = d.h, order_by = d.at}
d.r = d.at:row_number{partition_by = d.g, order_by = d.at}
O.Rows = Deal:filter(d.g:eq(1))
local out = O.Rows:with_namespace(O)
out.identifier = d.id.key[1]
out.r = d.r
out.other = d.id.key[1]:inverse(d.h + 2):with_namespace(s).r
return out
