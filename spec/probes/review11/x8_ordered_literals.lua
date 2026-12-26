
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local Cal, cal = base("Cal", tq.Day, {code = tq.Integer | nil}, {
  {ID = tq.value(tq.Day, "2026-01-01"), CODE = 1}, {ID = tq.value(tq.Day, "2026-01-02"), CODE = 2}, {ID = tq.value(tq.Day, "2026-01-03")}})
local function C(x) return cal.id.key[1]:inverse(x:to_date()):with_namespace(s).code end
local O = tq.file_namespace("output")
local E, e = base("E", tq.Integer, {k = tq.Integer, s = tq.String, d1 = tq.String | nil, d2 = tq.String | nil, d3 = tq.String | nil}, {
  {ID = 1, K = 1, S = "zz", D1 = "2026-01-01", D2 = "2026-01-02", D3 = "bad"},
  {ID = 2, K = 2, S = "5", D1 = "2026-01-02", D2 = "2026-01-03", D3 = "2026-01-01"},
  {ID = 3, K = 3, S = "zz", D1 = "2026-01-03", D2 = "2026-01-01", D3 = "2026-01-02"},
  {ID = 4, K = 3, S = "zz", D1 = "2026-01-01", D2 = "2026-01-02", D3 = "bad"},
  {ID = 5, K = 2, S = "zz", D1 = "2026-01-01", D2 = "2026-01-02", D3 = "2026-01-03"},
  {ID = 6, K = 2, S = "4", D1 = "2026-01-02", D2 = "2026-01-01", D3 = "2026-01-01"},
  {ID = 7, K = 1, S = "6", D1 = "2026-01-02", D2 = "2026-01-02", D3 = "bad"}})
local C1, C2, C3 = C(e.d1), C(e.d2), C(e.d3)
local out = E:with_namespace(O)
out.identifier = e.id.key[1]
out.x = E:case{{C1:eq(1), C2}, {C1:eq(2), E:case{{e.s:to_number():eq(5), C3}, default = -1}}}
out.y = E:case{{e.k:eq(1), E:case{{C2:eq(2), C1}}}}
out.z = E:case{{e.k:eq(2), E:case{{C3:eq(1), C2}}}}
out.w = E:case{{e.k:eq(3), E:case{{C2:eq(1), C3}}}}
return out
