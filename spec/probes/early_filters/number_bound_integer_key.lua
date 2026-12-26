-- Review O model a08_number_bound_integer_key; hand oracle in the comments below.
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
-- day < 2.5 on an Integer key. expected [cell,id,t]: [5,1,12],[7,2,12],[11,3,24],[11,4,24],[13,5,24]
O.Rows = Sale:filter(e.day:lt(2.5))
local out = O.Rows:with_namespace(O)
out.identifier = e.id.key[1]
out.cell = T:at(tq.tuple{day = e.day, user = e.user})
out.t = total:at(e.day)
return out
