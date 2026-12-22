local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
s.Deal = tq.dimension{key = tq.Integer}
local Deal = s.Deal
Deal:declare("status", tq.String)
local t = tq.catalog{schema = Deal, rows = {
  {ID = 1, STATUS = "paid"}, {ID = 2, STATUS = "paid"}, {ID = 3, STATUS = "all"}}}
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
for _, name in ipairs{"level", "axis", "n"} do
  levels[name] = levels:case{
    {levels:is(by_status), by_status[name]},
    {levels:is(total), total[name]},
  }
end
-- The fields of the union are published in a namespace this file does not
-- import. Each level keeps its own field as the only visible definition of
-- the name, so the reads inside the case above have one candidate.
local cube = tq.namespace("cube")
s:with_fields_in(cube).Levels = levels
return s.Levels:with_namespace(cube)
