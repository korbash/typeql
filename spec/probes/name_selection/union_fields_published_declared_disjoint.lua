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
-- The same union as in union_fields_declared_disjoint, published. `one_of`
-- is the proof that the two definitions of `x` are one function; the union
-- publishes it on its own domain.
local A = Deal:filter(Deal.status:eq("all"))
local B = Deal:filter(Deal.amount:lt(35))
A.x = A.amount
B.x = B.amount * 100
s.Parts = tq.one_of{A, B}
return s.Parts
