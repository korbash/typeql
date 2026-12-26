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
-- `Big` is defined through the read `Deal.amount`, and its own field
-- `amount` is published in a namespace this file imports. That field
-- cannot be a candidate of the read its domain is built from: a cell is
-- never its own input. On `Big` itself both definitions apply.
local other = tq.namespace("other")
tq.use(other)
local Big = Deal:filter(Deal.amount:gt(15))
Big.amount = Big.status
s:with_fields_in(other).Big = Big
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.amount = Deal.amount
out.big = Deal:is(s.Big)
return out
