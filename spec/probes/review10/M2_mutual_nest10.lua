
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local Ev, e = base("Ev", tq.Integer, {d1 = tq.String, d2 = tq.String, k = tq.Integer}, {
  {ID = 1, K = 1, D1 = "2026-01-01", D2 = "2026-01-01"},
  {ID = 2, K = 1, D1 = "bad", D2 = "2026-01-02"},
  {ID = 3, K = 2, D1 = "2026-01-01", D2 = "2026-01-02"},
  {ID = 4, K = 2, D1 = "2026-01-02", D2 = "bad"},
  {ID = 5, K = 3, D1 = "bad", D2 = "bad"}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String}, {
  {ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1"},
  {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2"}})
local A = cal.id.key[1]:inverse(e.d1:to_date()):with_namespace(s).name
local B = cal.id.key[1]:inverse(e.d2:to_date()):with_namespace(s).name
local O = tq.file_namespace("output")
local out = Ev:with_namespace(O)
out.identifier = e.id.key[1]
out.c1 = Ev:case{{e.k:eq(1), Ev:case{{B:eq("jan1"), A}, default = "n"}}, default = "-"}
out.c2 = Ev:case{{e.k:eq(2), Ev:case{{A:eq("jan1"), B}, default = "n"}}, default = "-"}
local x = out.c1
for i = 1, 10 do x = Ev:case{{e.k:eq(1), x:upper()}, {e.k:eq(2), Ev:case{{A:eq("jan1"), B}, default = x}}, default = x} end
out.x = x
return out
