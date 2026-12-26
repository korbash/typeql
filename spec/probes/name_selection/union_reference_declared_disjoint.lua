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
local n1, n2 = tq.namespace("n1"), tq.namespace("n2")
tq.use(n1)
tq.use(n2)
s.A = Deal:filter(Deal.status:eq("all"))
s.B = Deal:filter(Deal.amount:lt(35))
s.A:with_namespace(n1).x = Deal.amount
s.B:with_namespace(n2).x = Deal.amount * 100
s.U = tq.one_of{s.A, s.B}
s.Ref = tq.dimension{key = tq.Integer}
s.Ref:declare("u", s.U | nil)
local refs = tq.catalog{schema = s.Ref, rows = {{ID = 1, U = 1}, {ID = 2, U = 3}, {ID = 3}}}
refs.ID = s.Ref.id.key[1]
refs.U = s.Ref.u.id.key[1]
dwh.REF = refs
-- A reference to the union holds one of its facts.
local O = tq.file_namespace("output")
local out = s.Ref:with_namespace(O)
out.code = s.Ref.id.key[1]
out.x = s.Ref.u.x
return out
