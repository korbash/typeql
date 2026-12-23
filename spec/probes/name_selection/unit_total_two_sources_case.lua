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
local out = Deal:with_namespace(O)
out.code = Deal.id.key[1]
-- A comparison of two totals is a condition on every deal or on none.
out.size = Deal:case{{User:count():lt(Deal:count()), "fewer users"}, default = "more users"}
out.half = Deal:case{{Paid:count():gte(Deal:count() / 2), Deal.amount}, default = 0}
out.none = Deal:case{{User:count():gt(Deal:count()), Deal.amount}, default = 0}
out.kept = Deal:filter(User:count():lt(Deal:count())):count()
out.explicit = Deal:case{{User:count():at(tq.unit):lt(Deal:count():at(tq.unit)), "fewer users"}, default = "more users"}
return out
