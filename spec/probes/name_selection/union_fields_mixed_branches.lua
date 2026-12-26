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
s.B = Deal:filter(Deal.amount:lt(35))
s.B.x = Deal.amount * 100
local A = Deal:filter(Deal.status:eq("all"))
A.x = A.amount
-- A field of a local branch and a metric of a published branch are one
-- function: the declared disjointness does not depend on publication.
return tq.one_of{A, s.B}
