local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.E = tq.dimension()
local e = s.E:with_namespace(s)
e:declare("id", tq.Integer, {inverse = true})
e:declare("ts", tq.Time)
e:declare("zone", tq.String | nil)
local m = s.E:materialized_as{database = "fixture", table = "RQ_Z", key = {"ID"}}
m.ID = e.id
m.TS = e.ts
m.ZONE = e.zone
dwh.RQ_Z = m
e:require_storage{from = {dwh.RQ_Z}}
s.F = s.E:filter(e.ts:to_timezone(e.zone):to_day():eq(tq.value(tq.Day, "2024-02-29")))
local out = s.F:with_namespace(O)
out.id = e.id
return out
