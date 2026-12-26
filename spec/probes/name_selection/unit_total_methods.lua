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
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
-- Each method reads the total at tq.unit, with or without another operand on
-- the deal.
local deals, sum = Deal:count(), Deal.amount:sum()
out.code = Deal.id.key[1]
out.has_total = sum:is_not()
out.is_integer = deals:is(tq.Integer)
out.is_three = deals:is(3)
out.both = deals:gt(2):and_(sum:is_not())
out.either = deals:gt(5):or_(Deal.amount:gt(15))
out.negated = deals:gt(2):not_()
out.filled = sum:coalesce(0)
out.text = deals:to_string()
out.opposite = -deals
out.chosen = sum:is_not():choose(Deal.amount, 0)
out.found = Deal.id.key[1]:inverse(deals).status
return out
