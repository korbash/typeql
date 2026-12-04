
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.c, p.c}, {p.c, p.e}}
n[2] = n[1]:choose(n[1], p.b)
n[3] = n[2]:choose(n[2], p.c)
n[4] = n[1]:choose(p.e, n[1])
n[5] = n[1]:and_(n[4])
n[6] = n[5]:coalesce(n[2])
n[7] = q:coalesce(q2, D0)
n[8] = p.y:gt(3)
n[9] = P:case{{n[6], p.c}, {n[8], n[6]}, default = n[4]}
n[10] = n[8]:eq(n[6])
n[11] = p.x:eq(p.y)
n[12] = P:case{{n[11], q2}, {n[11], q2}}
n[13] = p.x:gt(0)
n[14] = P:case{{n[13], p.y}, default = p.x}
n[15] = n[11]:coalesce(n[6])
n[16] = p.x:eq(p.y)
n[17] = (p.x * 3)
n[18] = n[15]:not_()
n[19] = P:case{{n[18], n[18]}, {n[18], n[15]}}
n[20] = p.b:and_(n[8])
n[21] = n[12]:coalesce(n[12], D0)
n[22] = P:case{{n[20], n[14]}, default = p.y}
n[23] = P:case{{n[16], n[20]}, {n[15], n[4]}}
n[24] = n[23]:choose(n[12], n[7])
n[25] = n[20]:choose(p.x, p.x)
n[26] = n[19]:eq(n[16])
n[27] = n[24]:eq(J2)
n[28] = (n[25] * 3)
n[29] = n[20]:choose(p.x, n[28])
n[30] = n[29]:coalesce(n[25], 0)
n[31] = n[27]:choose(p.b, p.c)
n[32] = n[31]:coalesce(n[9])
n[33] = n[32]:choose(q2, n[24])
n[34] = n[30]:eq(n[30])
n[35] = n[34]:eq(n[34])
n[36] = n[35]:choose(q2, q2)
n[37] = (n[17] + n[29])
n[38] = n[22]:coalesce(n[37], 0)
n[39] = n[32]:and_(n[20])
n[40] = n[37]:gt(-1)
out.o1 = n[40]
out.o2 = n[38]
out.o3 = n[36]
out.o4 = n[31]
return out
