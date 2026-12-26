
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local C, c = base("C3", tq.Integer, {a = tq.String, b = tq.String, cc = tq.String, k = tq.Integer}, {
  {ID = 1, K = 1, A = "2026-01-02", B = "2026-01-03", CC = "bad"},
  {ID = 2, K = 2, A = "bad",        B = "2026-01-02", CC = "2026-01-02"},
  {ID = 3, K = 3, A = "2026-01-05", B = "bad",        CC = "2026-01-02"},
  {ID = 4, K = 1, A = "2026-01-09", B = "bad",        CC = "bad"},
})
local m = tq.value(tq.Day, "2026-01-02")
local A, Bv, Cv = c.a:to_date():eq(m), c.b:to_date():eq(m), c.cc:to_date():eq(m)
local out = C:with_namespace(tq.file_namespace("output"))
out.identifier = c.id.key[1]
out.x1 = C:case{{c.k:eq(1), C:case{{A, Bv}}}}
out.x2 = C:case{{c.k:eq(2), C:case{{Bv, Cv}}}}
out.x3 = C:case{{c.k:eq(3), C:case{{Cv, A}}}}
return out
