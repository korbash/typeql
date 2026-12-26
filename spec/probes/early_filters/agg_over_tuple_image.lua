-- Review O model e01_agg_over_tuple_image_scalar; hand oracle in the comments below.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Sale, e = base("Sale", tq.Integer, {day = tq.Integer | nil, user = tq.Integer, amount = tq.Integer | nil, pd = tq.Integer | nil}, {
  {ID = 1, DAY = 1, USER = 1, AMOUNT = 5, PD = 4}, {ID = 2, DAY = 1, USER = 2, AMOUNT = 7, PD = 3},
  {ID = 3, DAY = 2, USER = 1, AMOUNT = 11, PD = 1}, {ID = 4, DAY = 2, USER = 1, PD = 3},
  {ID = 5, DAY = 2, USER = 2, AMOUNT = 13, PD = 4}, {ID = 6, DAY = 3, USER = 1, AMOUNT = 17, PD = 1},
  {ID = 7, DAY = 4, USER = 2, AMOUNT = 20}, {ID = 8, USER = 1, AMOUNT = 23, PD = 2}})
local total = e.amount:sum{by = e.day}
local K = tq.tuple{day = e.day, user = e.user}
local T = e.amount:sum{by = K}
-- V sums G amounts by day over G facts; readers V at 2 and at 3. expected [id,v2,v3]: id 1 -> [1,24,17]
local G = K:image{"day", "user"}
G.amount = T
s.G = G
local g = s.G:with_namespace(s)
local V = g.amount:sum{by = g.day}
O.Rows = Sale:filter(e.id.key[1]:eq(1))
local out = O.Rows:with_namespace(O)
out.identifier = e.id.key[1]
out.v2 = V:at(e.day:literal(2, tq.Integer))
out.v3 = V:at(e.day:literal(3, tq.Integer))
return out
