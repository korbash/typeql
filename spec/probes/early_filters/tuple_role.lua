-- A tuple key read with a condition on one role restricts that role only.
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
e.cell_total = e.amount:sum{by = key}:at(tq.tuple{day = e.day, user = e.user})
O.Rows = Sale:filter(e.day:eq(2))
local out = O.Rows:with_namespace(O)
out.identifier = e.id.key[1]
out.cell_total = e.cell_total
return out
