local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.E = tq.dimension()
local e = s.E:with_namespace(s)
e:declare("id", tq.Integer, {inverse = true})
e:declare("ts", tq.Time | nil)
e:declare("ts2", tq.Time | nil)
e:declare("zone", tq.String | nil)
local m = s.E:materialized_as{database = "fixture", table = "Q3E", key = {"ID"}}
m.ID = e.id
m.TS = e.ts
m.TS2 = e.ts2
m.ZONE = e.zone
dwh.Q3E = m
e:require_storage{from = {dwh.Q3E}}
local function time(x) return tq.value(tq.Time, x) end
s.F = s.E:filter(e.ts:to_timezone(e.zone):is(time("2024-02-28T21:00:00Z"), time("2024-02-29T00:00:00Z")))
local out = s.F:with_namespace(O)
out.id = e.id
return out
