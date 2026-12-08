-- Review O2, G1: a tuple image filtered on day in {2} or null keeps the image
-- fact (null, 1).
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
-- tuple image filtered on user = 1 or day is null; reads amount of groups incl. (null,1)
-- filter day in {2}|null keeps image facts (2,1),(2,2),(null,1)
-- expected [amount, day, user]: [11,2,1],[13,2,2],[23,null,1]
local key = tq.tuple{day = e.day, user = e.user}
local G = key:image{"day", "user"}
G.amount = e.amount:sum{by = key}
s.G = G
local g = s.G:with_namespace(s)
O.Rows = s.G:filter(g.day:is(tq.value(tq.Integer, 2) | nil))
local out = O.Rows:with_namespace(O)
out.day = g.day
out.user = g.user
out.amount = g.amount
return out
