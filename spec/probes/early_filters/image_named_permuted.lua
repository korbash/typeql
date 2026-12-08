-- Review O model n25_image_named_permuted; hand oracle in the comments below.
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
-- named key {day, user} imaged with names {"user","day"}; filter i.day = 2
-- expected: either a diagnostic, or the rows whose field "day" holds value 2 (same as base)
local key = tq.tuple{day = e.day, user = e.user}
local I = key:image{"user", "day"}
I.amount = e.amount:sum{by = key}
s.I = I
local i = s.I:with_namespace(s)
O.Rows = s.I:filter(i.day:eq(2))
local out = O.Rows:with_namespace(O)
out.day = i.day
out.user = i.user
out.amount = i.amount
return out
