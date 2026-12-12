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
local per = e.id:count{by = e.ts:to_day()}
s.F = s.E:filter(e.ts:to_day():gte(tq.value(tq.Day, "2024-02-29"))):filter(e.ts:to_day():lt(tq.value(tq.Day, "2024-03-02")))
local out = s.F:with_namespace(O)
out.id = e.id
out.n = per:at(e.ts:to_day())
return out
