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
local out = Deal:with_namespace(O)
out.code = Deal.id.key[1]
local totals = tq.tuple{deals = Deal:count(), users = User:count()}
out.deals = totals.deals
out.users = totals.users
out.whole = totals
out.explicit = tq.tuple{deals = Deal:count():at(tq.unit), users = User:count():at(tq.unit)}
return out
