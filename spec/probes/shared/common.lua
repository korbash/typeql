local support = tq.use("probe_support")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = support.build(s, dwh)
tq.namespace("probe_common").build = function()
local P, p = base("P", tq.Integer, {
  d1 = tq.String, d2 = tq.String, ok = tq.Bool | nil, k = tq.Integer,
}, {
  {ID = 1, D1 = "2026-01-02", D2 = "2026-03-01", OK = true,  K = 1},
  {ID = 2, D1 = "2026-01-05", D2 = "invalid",    OK = false, K = 2},
  {ID = 3, D1 = "2026-01-02", D2 = "2026-02-01", OK = true,  K = 1},
  {ID = 4, D1 = "2026-01-07", D2 = "bad",        OK = true,  K = 2},
})
return {s = s, P = P, p = p, O = tq.file_namespace("output")}
end
