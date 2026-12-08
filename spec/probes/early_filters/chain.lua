-- An aggregate over an aggregate: the condition on the common day reaches
-- the first grouping.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Sale, e = base("Sale", tq.Integer, {day = tq.Integer | nil, user = tq.Integer, amount = tq.Integer | nil}, {
  {ID = 1, DAY = 1, USER = 1, AMOUNT = 5}, {ID = 2, DAY = 1, USER = 2, AMOUNT = 7},
  {ID = 3, DAY = 2, USER = 1, AMOUNT = 11}, {ID = 4, DAY = 2, USER = 1},
  {ID = 5, DAY = 2, USER = 2, AMOUNT = 13}, {ID = 6, DAY = 3, USER = 1, AMOUNT = 17},
  {ID = 7, DAY = 4, USER = 2, AMOUNT = 19}, {ID = 8, USER = 1, AMOUNT = 23}})
local key = tq.tuple{day = e.day, user = e.user}
local cells = key:image()
cells.t = e.amount:sum{by = key}
s.Cells = cells
local c = s.Cells:with_namespace(s)
local days = c.day:image{"day"}
days.daily = c.t:sum{by = c.day}
days.users = s.Cells:count{by = c.day}
s.Days = days
local d = s.Days:with_namespace(s)
O.Rows = s.Days:filter(d.day:eq(2))
local out = O.Rows:with_namespace(O)
out.day = d.day
out.daily = d.daily
out.users = d.users
return out
