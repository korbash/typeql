
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q2:coalesce(q2, D0)
n[2] = p.b:not_()
n[3] = n[2]:coalesce(p.c)
n[4] = p.x:lag{order_by = p.id.key[1]}
n[5] = (n[4] + 2)
n[6] = n[2]:and_(p.c)
n[7] = (n[5] * 2)
n[8] = p.e:eq(n[6])
n[9] = p.e:and_(n[8])
n[10] = n[6]:or_(n[3])
n[11] = n[1]:coalesce(n[1], D0)
n[12] = n[1]:to_month()
n[13] = n[8]:eq(n[2])
n[14] = n[8]:choose(n[8], n[2])
n[15] = q:to_month()
n[16] = p.y:gt(3)
n[17] = n[16]:choose(n[12], n[1])
n[18] = n[8]:or_(n[13])
n[19] = P:case{{n[9], n[16]}, {n[2], n[2]}}
n[20] = n[7]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[21] = n[19]:eq(n[19])
n[22] = n[12]:eq(J2)
n[23] = P:case{{n[22], n[11]}}:max{by = p.g}:at(p.g)
n[24] = p.y:gt(3)
n[25] = P:case{{n[24], p.x}, default = p.y}
n[26] = P:case{{n[21], n[15]}}:max{by = p.g}:at(p.g)
n[27] = n[25]:lag{order_by = p.id.key[1]}
n[28] = n[22]:choose(n[15], n[26])
n[29] = n[24]:choose(n[4], n[27])
n[30] = n[29]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[31] = n[15]:coalesce(n[1], D0)
n[32] = P:case{{n[24], n[15]}}:max{by = p.g}:at(p.g)
n[33] = n[16]:not_()
n[34] = n[32]:eq(J1)
n[35] = n[19]:not_()
n[36] = n[33]:coalesce(n[21])
out.o1 = n[36]
out.o2 = n[30]
out.o3 = n[32]
out.o4 = n[8]
return out
