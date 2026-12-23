local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
s.Deal = tq.dimension{key = tq.Integer}
local Deal = s.Deal
Deal:declare("status", tq.String)
Deal:declare("amount", tq.Integer)
local t = tq.catalog{schema = Deal, rows = {
  {ID = 1, STATUS = "paid", AMOUNT = 10}, {ID = 2, STATUS = "paid", AMOUNT = 30}, {ID = 3, STATUS = "all", AMOUNT = 60}}}
t.ID = Deal.id.key[1]
t.STATUS = Deal.status
t.AMOUNT = Deal.amount
dwh.DEALS = t
s.User = tq.dimension{key = tq.Integer}
local User = s.User
User:declare("name", tq.String)
local users = tq.catalog{schema = User, rows = {{ID = 1, NAME = "ann"}, {ID = 2, NAME = "bob"}}}
users.ID = User.id.key[1]
users.NAME = User.name
dwh.USERS = users
local O = tq.file_namespace("output")
-- Totals of two independent dimensions, read on the users.
local out = User:with_namespace(O)
out.name = User.name
out.ratio = User:count() / Deal:count()
out.explicit = User:count():at(tq.unit) / Deal:count():at(tq.unit)
out.at_unit = (User:count() / Deal:count()):at(tq.unit)
out.rest = Deal.amount:sum() - User:count() - Deal:count()
return out
