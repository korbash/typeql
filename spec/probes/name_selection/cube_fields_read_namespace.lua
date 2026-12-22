local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
s.Deal = tq.dimension{key = tq.Integer}
local Deal = s.Deal
Deal:declare("status", tq.String)
local t = tq.catalog{schema = Deal, rows = {{ID = 1, STATUS = "paid"}}}
t.ID = Deal.id.key[1]
t.STATUS = Deal.status
dwh.DEALS = t
local detail = tq.tuple{level = "status", axis = Deal.status}
local by_status = detail:image()
by_status.n = Deal:count{by = detail}
local grand = tq.tuple{level = "", axis = tq.unit}
local total = grand:image()
total.n = Deal:count():at(tq.unit)
local levels = tq.one_of{by_status, total}
-- The union publishes `n` in the namespace this file imports, on a domain
-- that contains both levels. The published field is computed from the
-- reads of `n` on each level, so it cannot be a candidate of those reads:
-- a cell is never its own input. The probe pins only that this model
-- builds. How an explicit field of a union relates to the same-named
-- fields of its branches for other readers is not decided here.
levels.n = levels:case{
  {levels:is(by_status), by_status.n},
  {levels:is(total), total.n},
}
s.Levels = levels
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.status = Deal.status
return out
