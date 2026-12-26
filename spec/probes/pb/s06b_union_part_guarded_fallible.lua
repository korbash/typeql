
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02"},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02"},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02"},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02"},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02"},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02"}})
local p, P, out, day = m.p, m.P, m.out, m.day
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
local n = m.s
n.Item = tq.dimension{key = tq.product{src = tq.value(tq.String, "a"), k = tq.Integer} | tq.product{src = tq.value(tq.String, "b"), k = tq.Integer}}
local it = n.Item:with_namespace(n)

it:declare("txt", tq.String | nil)
local phys = tq.file_namespace("phys2")
local t1 = tq.catalog{schema = n.Item:filter(it.id.key.src:eq("a")), rows = {{K = 1, TXT = "2026-01-01"}, {K = 2}, {K = 3, TXT = "2026-01-03"}}}
t1.K = it.id.key.k
t1.TXT = it.txt
phys.T1 = t1
local t2 = tq.catalog{schema = n.Item:filter(it.id.key.src:eq("b")), rows = {{K = 101, TXT = "bad"}, {K = 102, TXT = "bad"}}}
t2.K = it.id.key.k
t2.TXT = it.txt
phys.T2 = t2
it:require_storage{from = {phys.T1, phys.T2}}
local o = n.Item:with_namespace(m.O)
o.identifier = it.id.key.k
local dd = it.txt:to_date()
o.v = n.Item:case{{it.id.key.src:eq("a"), dd}}
o.n = n.Item:case{{it.id.key.src:eq("a"), m.cn(dd)}, default = "b-part"}
return o
