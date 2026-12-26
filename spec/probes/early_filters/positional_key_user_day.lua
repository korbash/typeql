-- Review O model h03_positional_key_user_day; hand oracle in the comments below.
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
-- key (user, day); rows day = 2. expected [cell,id]: [11,3],[11,4],[13,5]
O.Rows = Sale:filter(e.day:eq(2))
local out = O.Rows:with_namespace(O)
out.identifier = e.id.key[1]
out.cell = e.amount:sum{by = tq.tuple(e.user, e.day)}:at(tq.tuple(e.user, e.day))
return out
