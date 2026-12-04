
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.b, q}, {p.c, q}}
n[2] = (p.x * 2)
n[3] = P:case{{p.e, q2}, {p.b, n[1]}}
n[4] = p.b:not_()
n[5] = (p.x * 3)
n[6] = p.b:choose(p.y, n[2])
n[7] = n[3]:to_month()
n[8] = p.b:choose(n[3], q)
n[9] = n[5]:coalesce(n[6], 0)
n[10] = n[9]:coalesce(p.x, 0)
n[11] = n[4]:choose(p.c, p.c)
n[12] = p.e:choose(n[1], n[3])
n[13] = P:case{{p.e, n[8]}, {p.b, n[1]}}
n[14] = n[2]:coalesce(n[2], 0)
n[15] = n[4]:coalesce(n[4])
n[16] = (n[10] * 2)
n[17] = n[11]:not_()
n[18] = p.e:choose(n[17], n[17])
n[19] = n[13]:to_month()
n[20] = n[7]:eq(J2)
n[21] = (n[16] - 3)
n[22] = n[19]:coalesce(n[19], D0)
n[23] = n[14]:gt(0)
n[24] = p.e:coalesce(n[4])
n[25] = p.c:eq(n[24])
n[26] = n[22]:coalesce(n[22], D0)
n[27] = n[21]:coalesce(n[14], 0)
n[28] = n[25]:or_(n[17])
n[29] = q:coalesce(n[12], D0)
n[30] = (n[27] - 3)
n[31] = n[29]:eq(J1)
n[32] = n[10]:eq(n[14])
n[33] = n[32]:or_(p.b)
n[34] = P:case{{n[32], n[29]}, {n[28], n[19]}}
n[35] = n[33]:choose(n[19], n[22])
n[36] = P:case{{n[32], n[19]}, {n[33], n[26]}}
n[37] = n[31]:choose(n[35], n[26])
n[38] = P:case{{p.b, n[35]}, {n[11], n[26]}}
n[39] = n[21]:eq(n[10])
n[40] = n[27]:eq(n[27])
out.o1 = n[40]
out.o2 = n[30]
out.o3 = n[38]
out.o4 = n[4]
return out
