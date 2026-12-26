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
-- A nested one_of keeps its claim. The inner union has one field `n` for
-- its two levels; on the outer union it meets the field of the total.
local function level(name, axis)
  local key = tq.tuple{level = name, axis = axis}
  local rows = key:image()
  rows.n = Deal:count{by = key}
  return rows
end
local total = tq.tuple{level = "", axis = tq.unit}:image()
total.n = Deal:count()
local details = tq.one_of{level("status", Deal.status), level("amount", Deal.amount:to_string())}
return tq.one_of{details, total}
