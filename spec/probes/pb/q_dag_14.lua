
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:gt(1)
n[2] = p.b:choose(p.x, p.y)
n[3] = p.y:eq(p.y)
n[4] = n[1]:eq(p.e)
n[5] = q2:coalesce(q2, D0)
n[6] = n[5]:coalesce(q2, D0)
n[7] = q:coalesce(n[6], D0)
n[8] = P:case{{p.b, p.x}, default = p.y}
n[9] = p.e:eq(p.e)
n[10] = n[9]:coalesce(n[9])
n[11] = n[1]:choose(n[7], n[7])
n[12] = P:case{{n[4], n[5]}, {n[10], n[6]}}
n[13] = P:case{{p.e, p.y}, default = n[8]}
n[14] = n[13]:eq(n[13])
n[15] = n[4]:choose(n[3], n[4])
n[16] = P:case{{n[10], n[7]}, {n[15], n[6]}}
n[17] = n[10]:not_()
n[18] = n[7]:coalesce(n[6], D0)
n[19] = P:case{{n[17], n[6]}, {n[17], n[12]}}
n[20] = (p.x - 1)
n[21] = n[13]:eq(p.x)
n[22] = p.c:choose(n[19], n[5])
n[23] = n[15]:choose(n[12], n[22])
n[24] = P:case{{n[21], p.x}, default = n[20]}
n[25] = n[5]:coalesce(n[12], D0)
n[26] = n[14]:or_(n[10])
n[27] = P:case{{n[26], n[24]}, default = p.y}
n[28] = n[22]:to_month()
n[29] = (n[27] + n[13])
n[30] = P:case{{n[17], p.y}, default = n[20]}
n[31] = n[28]:to_month()
n[32] = P:case{{n[14], n[29]}, default = n[30]}
n[33] = n[1]:choose(n[23], q2)
n[34] = n[8]:gt(-1)
out.o1 = n[34]
out.o2 = n[32]
out.o3 = n[33]
out.o4 = n[26]
return out
