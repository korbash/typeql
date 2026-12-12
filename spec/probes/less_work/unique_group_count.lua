-- COUNT over a group that is one row still distinguishes a null value (0)
-- from a missing group: the grouping stays.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Day = tq.dimension()
local d = s.Day:with_namespace(s)
d:declare("day", tq.Integer, {inverse = true})
d:declare("v", tq.Integer | nil)
local t = s.Day:materialized_as{database = "fixture", table = "LW_D", key = {"DAY"}}
t.DAY = d.day
t.V = d.v
dwh.LW_D = t
d:require_storage{from = {dwh.LW_D}}
local out = s.Day:with_namespace(O)
out.day = d.day
out.top = d.v:max{by = d.day}:at(d.day)
out.n = d.v:count{by = d.day}:at(d.day)
return out
