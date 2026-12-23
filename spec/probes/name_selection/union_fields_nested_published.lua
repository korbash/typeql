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
-- Each union adds its own formula over the selected `n`. The published fields
-- are the functions of the local unions, so no name gets a second definition.
local function level(name, axis)
  local key = tq.tuple{level = name, axis = axis}
  local rows = key:image()
  rows.n = Deal:count{by = key}
  return rows
end
local total = tq.tuple{level = "", axis = tq.unit}:image()
total.n = Deal:count()
local details = tq.one_of{level("status", Deal.status), level("amount", Deal.amount:to_string())}
details.double = details.n * 2
local levels = tq.one_of{details, total}
levels.next = levels.n + 1
s.Levels = levels
return s.Levels
