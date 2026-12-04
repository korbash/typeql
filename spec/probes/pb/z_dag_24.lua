
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q:to_month()
n[2] = p.e:or_(p.b)
n[3] = p.c:choose(p.x, p.y)
n[4] = P:case{{n[2], q}, {p.e, n[1]}}
n[5] = P:case{{p.e, p.c}, {n[2], p.c}, default = p.c}
n[6] = P:case{{p.e, n[1]}, {n[5], n[4]}}
n[7] = P:case{{n[5], n[5]}, {n[5], p.c}}
n[8] = p.e:choose(p.x, n[3])
n[9] = P:case{{n[5], n[4]}, {p.c, n[4]}}
n[10] = p.c:choose(n[8], n[8])
n[11] = p.c:choose(q, q2)
n[12] = P:case{{p.b, n[11]}, {n[7], n[6]}}
n[13] = n[5]:choose(q, n[1])
n[14] = n[5]:or_(n[5])
n[15] = n[13]:eq(J3)
n[16] = n[15]:eq(n[15])
n[17] = n[12]:to_month()
n[18] = P:case{{n[5], n[10]}, default = n[10]}
n[19] = n[15]:and_(n[16])
n[20] = n[8]:coalesce(p.y, 0)
n[21] = n[5]:choose(n[17], n[13])
n[22] = n[19]:choose(n[21], n[11])
n[23] = P:case{{n[16], n[21]}, {n[5], n[11]}}
n[24] = n[19]:choose(n[13], q)
n[25] = n[19]:choose(n[23], n[17])
n[26] = (n[8] + n[18])
n[27] = n[7]:choose(n[25], n[24])
n[28] = P:case{{n[14], n[18]}, default = n[26]}
n[29] = n[26]:coalesce(n[10], 0)
n[30] = n[5]:choose(n[3], n[18])
n[31] = n[19]:and_(p.b)
n[32] = (p.x - 3)
n[33] = P:case{{n[14], n[27]}, {n[16], n[23]}}
n[34] = n[27]:to_month()
n[35] = (n[32] * 2)
n[36] = n[28]:coalesce(n[35], 0)
n[37] = n[34]:coalesce(n[27], D0)
n[38] = n[15]:eq(n[14])
n[39] = P:case{{n[7], n[16]}, {n[38], n[5]}}
n[40] = n[19]:coalesce(n[31])
out.o1 = n[40]
out.o2 = n[36]
out.o3 = n[37]
out.o4 = n[5]
return out
