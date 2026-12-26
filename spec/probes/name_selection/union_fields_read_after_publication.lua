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
local A = Deal:filter(Deal.status:eq("paid"))
local B = Deal:filter(Deal.status:eq("all"))
A.x = Deal.amount + 1
B.x = Deal.amount + 2
local U = tq.one_of{A, B}
s.U = U
-- The published field of the union and the fields of its branches are one
-- function, so the local handles still read one name.
local O = tq.file_namespace("output")
local o = s.U:with_namespace(O)
o.code = Deal.id.key[1]
o.published = s.U.x
o.by_handle = U.x
o.by_branch = A.x
return o
