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
Deal.y = Deal.amount + 1
local A = Deal:filter(Deal.status:eq("all"))
local B = Deal:filter(Deal.amount:lt(35))
A.y = A.amount
local U = tq.one_of{A, B}
-- Publishing the union publishes `y` on it, and the name has two definitions
-- there: the publication is where the error is reported.
local r = tq.namespace("r")
s:with_fields_in(r).U = U
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.code = Deal.id.key[1]
out.in_union = Deal:is(U)
out.facts = U:count()
return out
