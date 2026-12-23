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
local Paid = Deal:filter(Deal.status:eq("paid"))
local O = tq.file_namespace("output")
-- On tq.Unit the same formulas give one row.
local out = tq.Unit:with_namespace(O)
out.share = Paid:count() / Deal:count()
out.explicit = Paid:count():at(tq.unit) / Deal:count():at(tq.unit)
out.ratio = User:count() / Deal:count()
out.users = tq.tuple{deals = Deal:count(), users = User:count()}.users
out.size = tq.Unit:case{{User:count():lt(Deal:count()), User:count()}, default = Deal:count()}
return out
