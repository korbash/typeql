
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.y:eq(p.y)
n[2] = P:case{{n[1], q}, {p.c, q2}}
n[3] = p.x:eq(p.x)
n[4] = p.x:gt(4)
n[5] = P:case{{n[1], p.e}, {p.b, p.c}, default = n[1]}
n[6] = p.x:gt(4)
n[7] = p.e:or_(p.e)
n[8] = p.x:eq(p.x)
n[9] = n[6]:choose(n[8], n[6])
n[10] = P:case{{n[9], n[8]}, {n[9], n[7]}}
n[11] = q2:to_month()
n[12] = n[10]:eq(n[8])
n[13] = n[9]:eq(n[8])
n[14] = p.x:gt(3)
n[15] = q:to_month()
n[16] = n[11]:coalesce(n[15], D0)
n[17] = (p.x * 3)
n[18] = n[10]:coalesce(n[3])
n[19] = n[11]:to_month()
n[20] = p.x:eq(p.y)
n[21] = (p.y * 2)
n[22] = P:case{{n[9], n[20]}, {n[18], p.b}, default = n[5]}
n[23] = (n[21] - 1)
n[24] = n[19]:to_month()
n[25] = n[16]:coalesce(n[24], D0)
n[26] = n[23]:gt(4)
n[27] = (n[21] - 3)
n[28] = P:case{{n[26], n[20]}, {n[26], n[22]}, default = n[18]}
n[29] = n[25]:eq(J3)
n[30] = n[29]:choose(n[16], n[16])
n[31] = P:case{{n[20], n[5]}, {n[29], n[29]}}
n[32] = n[27]:coalesce(n[21], 0)
n[33] = n[31]:choose(p.y, n[17])
n[34] = (n[33] * 2)
local o = m.view(P:filter(n[12]))
o.o1 = n[31]
o.o2 = n[34]
o.o3 = n[30]
o.o4 = n[28]
return o
