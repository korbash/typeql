-- Review O2, G1: a window partitioned by a tuple read for g in {1} or null keeps
-- the partition (null, 2).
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
-- partition (g,h): (1,1): ids 1,6 -> 1,2; (1,2): id 2 -> 1; (null,2): id 7 -> 1. expected [id,r]: [1,1],[2,1],[6,2],[7,1]
d.r = d.at:row_number{partition_by = tq.tuple{g = d.g, h = d.h}, order_by = d.at}
O.Rows = Deal:filter(d.g:is(tq.value(tq.Integer, 1) | nil))
local out = O.Rows:with_namespace(O)
out.identifier = d.id.key[1]
out.r = d.r
return out
