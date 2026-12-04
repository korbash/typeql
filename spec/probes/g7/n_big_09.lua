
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
n[1] = p.x:eq(p.y)
n[2] = p.y:eq(p.x)
n[3] = n[1]:choose(p.e, p.e)
n[4] = (p.y - 2)
n[5] = q2:coalesce(q, D0)
n[6] = q:coalesce(q, D0)
n[7] = (p.y * 3)
n[8] = P:case{{n[3], n[2]}, {n[3], p.c}, default = n[3]}
n[9] = n[8]:coalesce(n[3])
n[10] = P:case{{n[1], q}, {n[2], n[6]}}
n[11] = P:case{{n[2], p.y}, default = n[7]}
n[12] = n[9]:and_(n[1])
n[13] = p.e:choose(n[7], p.y)
n[14] = P:case{{n[12], n[7]}, default = n[11]}
n[15] = n[12]:or_(n[12])
n[16] = P:case{{n[9], q2}, {n[12], n[6]}}
n[17] = P:case{{n[12], n[2]}, {n[9], n[15]}}
n[18] = q2:eq(J2)
n[19] = n[11]:coalesce(p.x, 0)
n[20] = n[8]:and_(n[12])
n[21] = p.c:choose(q, n[6])
n[22] = n[20]:choose(n[14], n[14])
n[23] = n[15]:and_(n[20])
n[24] = n[23]:or_(n[23])
n[25] = (p.y * 3)
n[26] = n[21]:to_month()
n[27] = (n[14] - n[25])
n[28] = (n[13] + 2)
n[29] = n[20]:choose(n[22], n[14])
n[30] = (n[19] - 2)
n[31] = n[16]:eq(J1)
n[32] = n[21]:to_month()
n[33] = (n[22] - 1)
n[34] = p.y:coalesce(n[30], 0)
n[35] = n[24]:choose(n[32], n[32])
n[36] = n[9]:coalesce(n[31])
n[37] = n[16]:coalesce(n[32], D0)
n[38] = n[20]:choose(n[5], n[5])
n[39] = P:case{{n[36], q2}, {n[36], n[38]}}
n[40] = n[38]:to_month()
n[41] = p.c:coalesce(n[2])
n[42] = n[15]:coalesce(n[36])
n[43] = n[42]:not_()
n[44] = n[34]:gt(3)
n[45] = n[37]:to_month()
n[46] = n[44]:choose(n[34], n[29])
n[47] = P:case{{n[20], p.c}, {n[44], n[42]}}
n[48] = P:case{{n[44], n[46]}, default = n[34]}
out.o1 = n[47]
out.o2 = n[48]
out.o3 = n[45]
out.o4 = n[42]
return out
