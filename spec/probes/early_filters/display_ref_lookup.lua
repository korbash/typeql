-- Review O, F1: an explicit metric reads a stage on another fact; the stage
-- restricted by the image filter must still serve it.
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
local Prev, p = base("Prev", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "a"}, {ID = 2, NAME = "b"}, {ID = 3, NAME = "c"}, {ID = 4, NAME = "d"}})
local days = e.day:image{"day"}
days.total = e.amount:sum{by = e.day}
s.Days = days
local d = s.Days:with_namespace(s)
p.total = total:at(p.id.key[1])
O.Rows = s.Days:filter(d.day:eq(2))
local out = O.Rows:with_namespace(O)
out.day = d.day
out.total = d.total
out.p = p.id.key[1]:inverse(d.day - 1):with_namespace(s).total
return out
