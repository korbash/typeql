
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q:eq(J1)
n[2] = p.b:coalesce(p.b)
n[3] = q:to_month()
n[4] = p.y:gt(-1)
n[5] = P:case{{p.e, p.c}, {n[4], n[4]}}
n[6] = q2:to_month()
n[7] = p.y:coalesce(p.x, 0)
n[8] = p.y:gt(-1)
n[9] = p.b:choose(n[8], n[1])
n[10] = n[2]:choose(q2, q)
n[11] = P:case{{n[9], p.c}, {p.c, n[5]}, default = n[5]}
n[12] = n[7]:gt(0)
n[13] = (p.y - 1)
n[14] = n[12]:not_()
n[15] = P:case{{n[11], n[10]}, {n[14], n[3]}}
n[16] = n[14]:choose(n[12], n[14])
n[17] = n[8]:choose(n[10], n[15])
n[18] = p.c:and_(n[16])
n[19] = p.x:gt(-2)
n[20] = P:case{{n[16], n[19]}, {p.e, n[16]}}
n[21] = n[15]:to_month()
n[22] = n[20]:coalesce(n[20])
n[23] = n[22]:choose(n[22], n[11])
n[24] = p.e:eq(n[18])
n[25] = (n[7] * 3)
n[26] = n[24]:choose(n[20], n[24])
n[27] = P:case{{n[23], n[10]}, {n[26], q2}}
n[28] = n[13]:coalesce(n[25], 0)
n[29] = n[27]:eq(J3)
n[30] = n[15]:eq(J1)
n[31] = (n[13] * 2)
n[32] = n[2]:choose(n[12], n[30])
n[33] = n[32]:or_(n[30])
n[34] = n[33]:and_(n[33])
n[35] = n[21]:to_month()
n[36] = (n[25] + p.y)
n[37] = n[33]:or_(n[12])
n[38] = n[37]:eq(n[37])
n[39] = n[27]:coalesce(n[17], D0)
n[40] = n[38]:choose(n[38], n[22])
n[41] = n[40]:eq(n[40])
n[42] = n[37]:and_(n[8])
n[43] = n[41]:eq(n[16])
n[44] = n[40]:not_()
n[45] = n[21]:coalesce(n[17], D0)
n[46] = n[25]:eq(n[13])
n[47] = P:case{{n[46], n[31]}, default = n[25]}
n[48] = (n[7] - 1)
n[49] = (n[48] + 1)
n[50] = n[44]:not_()
n[51] = (n[49] * 2)
n[52] = n[50]:choose(p.b, n[50])
n[53] = p.e:and_(n[37])
n[54] = n[39]:coalesce(n[45], D0)
n[55] = n[44]:choose(n[54], n[54])
n[56] = n[50]:eq(n[46])
out.o1 = n[56]
out.o2 = n[51]
out.o3 = n[55]
out.o4 = n[38]
return out
