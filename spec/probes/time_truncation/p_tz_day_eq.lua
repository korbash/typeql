local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.E = tq.dimension()
local e = s.E:with_namespace(s)
e:declare("id", tq.Integer, {inverse = true})
e:declare("ts", tq.Time | nil)
e:declare("d", tq.Date | nil)
e:declare("zone", tq.String)
local m = s.E:materialized_as{database = "fixture", table = "RQ_T", key = {"ID"}}
m.ID = e.id
m.TS = e.ts
m.D = e.d
m.ZONE = e.zone
dwh.RQ_T = m
e:require_storage{from = {dwh.RQ_T}}
local function day(x) return tq.value(tq.Day, x) end
local function time(x) return tq.value(tq.Time, x) end
local out = s.E:with_namespace(O)
out.id = e.id
out.f = e.ts:to_timezone(e.zone):to_day():eq(day("2024-02-29"))
return out
