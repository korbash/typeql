-- Review O model n03_image_positional_names; hand oracle in the comments below.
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
-- positional key (user, day) named {"day","user"}: role "day" is the USER value.
-- filter day = 2 keeps user 2 groups: (2,1)=7,(2,2)=13,(2,4)=20
local key = tq.tuple(e.user, e.day)
local I = key:image{"day", "user"}
I.amount = e.amount:sum{by = key}
s.I = I
local i = s.I:with_namespace(s)
O.Rows = s.I:filter(i.day:eq(2))
local out = O.Rows:with_namespace(O)
out.day = i.day
out.user = i.user
out.amount = i.amount
return out
