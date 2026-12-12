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
local per = e.id:count{by = e.ts:to_day()}
local all = e.id:count{by = e.ts:to_day():gte(day("2024-02-28")):and_(e.ts:to_day():lte(day("2024-02-29")))}
s.F = s.E:filter(e.ts:to_day():gt(day("2024-02-27"))):filter(e.ts:to_day():lte(day("2024-02-29")))
local out = s.F:with_namespace(O)
out.id = e.id
out.n = per:at(e.ts:to_day())
out.m = all:at(e.ts:to_day():gte(day("2024-02-28")):and_(e.ts:to_day():lte(day("2024-02-29"))))
return out
