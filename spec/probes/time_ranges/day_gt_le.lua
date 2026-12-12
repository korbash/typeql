local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.E = tq.dimension()
local e = s.E:with_namespace(s)
e:declare("id", tq.Integer, {inverse = true})
e:declare("ts", tq.Time | nil)
e:declare("zone", tq.String)
local m = s.E:materialized_as{database = "fixture", table = "TR_E", key = {"ID"}}
m.ID = e.id
m.TS = e.ts
m.ZONE = e.zone
dwh.TR_E = m
e:require_storage{from = {dwh.TR_E}}
s.F = s.E:filter(e.ts:to_day():gt(tq.value(tq.Day, "2024-02-28"))):filter(e.ts:to_day():lte(tq.value(tq.Day, "2024-03-01")))
local out = s.F:with_namespace(O)
out.id = e.id
return out
