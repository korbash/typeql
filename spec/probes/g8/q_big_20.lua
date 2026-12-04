
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = (p.y + p.x)
n[2] = p.x:eq(p.x)
n[3] = n[2]:coalesce(n[2])
n[4] = n[3]:choose(q, q)
n[5] = n[4]:eq(J3)
n[6] = q:coalesce(q2, D0)
n[7] = n[5]:or_(n[5])
n[8] = p.c:choose(n[4], n[4])
n[9] = n[2]:not_()
n[10] = n[1]:gt(-1)
n[11] = (p.y * 3)
n[12] = n[2]:choose(q, n[8])
n[13] = n[1]:eq(n[11])
n[14] = p.x:coalesce(n[11], 0)
n[15] = n[14]:eq(n[1])
n[16] = n[13]:choose(n[1], p.x)
n[17] = P:case{{n[15], n[12]}, {n[15], n[12]}}
n[18] = n[14]:gt(1)
n[19] = n[18]:or_(n[18])
n[20] = n[19]:not_()
n[21] = n[10]:not_()
n[22] = n[4]:eq(J3)
n[23] = n[22]:choose(n[16], p.y)
n[24] = n[18]:choose(n[11], n[11])
n[25] = n[22]:or_(n[18])
n[26] = n[15]:not_()
n[27] = n[3]:eq(n[25])
n[28] = n[1]:gt(2)
n[29] = (n[1] - n[1])
n[30] = n[11]:eq(n[11])
n[31] = n[23]:coalesce(n[24], 0)
n[32] = P:case{{n[25], n[30]}, {n[28], n[30]}, default = n[28]}
n[33] = n[27]:choose(n[17], n[17])
n[34] = P:case{{p.c, n[30]}, {n[2], n[30]}}
n[35] = P:case{{n[34], n[12]}, {n[34], q2}}
n[36] = n[27]:choose(n[17], n[35])
n[37] = n[29]:coalesce(n[31], 0)
n[38] = n[34]:and_(n[26])
n[39] = n[19]:not_()
n[40] = n[10]:eq(n[7])
out.o1 = n[40]
out.o2 = n[37]
out.o3 = n[36]
out.o4 = n[15]
return out
