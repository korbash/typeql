
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = (p.x + p.x:lag{order_by = p.id.key[1]}:coalesce(0))
n[2] = (n[1] + n[1]:lag{order_by = p.id.key[1]}:coalesce(0))
n[3] = (n[2] + n[2]:lag{order_by = p.id.key[1]}:coalesce(0))
n[4] = (n[3] + n[3]:lag{order_by = p.id.key[1]}:coalesce(0))
n[5] = (n[4] + n[4]:lag{order_by = p.id.key[1]}:coalesce(0))
n[6] = (n[5] + n[5]:lag{order_by = p.id.key[1]}:coalesce(0))
n[7] = (n[6] + n[6]:lag{order_by = p.id.key[1]}:coalesce(0))
n[8] = (n[7] + n[7]:lag{order_by = p.id.key[1]}:coalesce(0))
n[9] = (n[8] + n[8]:lag{order_by = p.id.key[1]}:coalesce(0))
n[10] = (n[9] + n[9]:lag{order_by = p.id.key[1]}:coalesce(0))
n[11] = (n[10] + n[10]:lag{order_by = p.id.key[1]}:coalesce(0))
n[12] = (n[11] + n[11]:lag{order_by = p.id.key[1]}:coalesce(0))
n[13] = (n[12] + n[12]:lag{order_by = p.id.key[1]}:coalesce(0))
n[14] = (n[13] + n[13]:lag{order_by = p.id.key[1]}:coalesce(0))
n[15] = (n[14] + n[14]:lag{order_by = p.id.key[1]}:coalesce(0))
n[16] = (n[15] + n[15]:lag{order_by = p.id.key[1]}:coalesce(0))
out.v = n[16]
return out
