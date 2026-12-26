-- A literal in the key of a lookup restricts the groups to that role value.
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
local per_user = e.amount:sum{by = tq.tuple{day = e.day, user = e.user}}
local User, u = base("User", tq.Integer, {name = tq.String}, {
  {ID = 1, NAME = "ann"}, {ID = 2, NAME = "bob"}, {ID = 3, NAME = "eve"}})
u.second_day = per_user:at(tq.tuple{day = 2, user = u.id.key[1]})
local out = User:with_namespace(O)
out.name = u.name
out.second_day = u.second_day
return out
