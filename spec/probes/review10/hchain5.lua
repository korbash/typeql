
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("P", tq.Integer, {ds = tq.String, c = tq.Integer, d = tq.Integer}, {
  {ID = 1, DS = "2026-01-01", C = 1, D = 1}, {ID = 2, DS = "2026-01-02", C = 1, D = 2},
  {ID = 3, DS = "2026-01-03", C = 2, D = 3}, {ID = 4, DS = "2026-01-02", C = 3, D = 0}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String}, {
  {ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2"},
  {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3"}})
local Num, num = base("Num", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "one"}, {ID = 2, NAME = "two"}, {ID = 3, NAME = "three"}})
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local v0 = P:with_namespace(s)
s.V1 = P:filter(v0.c:ne(2):and_(cn(v0.ds:to_date()).name:ne("jan3")))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(nn(v1.d * 2 + 1 - 2 * v1.d).name:ne("zz"))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(nn(v2.d * 3 + 1 - 3 * v2.d).name:ne("zz"))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(nn(v3.d * 4 + 1 - 4 * v3.d).name:ne("zz"))
local v4 = s.V4:with_namespace(s)
s.V5 = s.V4:filter(nn(v4.d * 5 + 1 - 5 * v4.d).name:ne("zz"))
local v5 = s.V5:with_namespace(s)
local out = s.V5:with_namespace(O)
out.identifier = v5.id.key[1]
out.f = cn(v5.ds:to_date()).name
return out
