
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.y:gt(4)
n[2] = p.c:or_(n[1])
n[3] = n[2]:choose(q2, q2)
n[4] = P:case{{p.e, q2}}:max{by = p.g}:at(p.g)
n[5] = P:case{{n[2], n[3]}}:max{by = p.g}:at(p.g)
n[6] = p.e:choose(p.e, n[1])
n[7] = p.y:sum{by = p.g}:at(p.g)
n[8] = n[7]:gt(0)
n[9] = n[2]:choose(q2, q)
n[10] = (n[7] - 2)
n[11] = P:case{{n[2], n[9]}}:max{by = p.g}:at(p.g)
n[12] = p.e:not_()
n[13] = p.y:sum{by = p.g}:at(p.g)
n[14] = n[10]:eq(n[7])
n[15] = p.x:lag{order_by = p.id.key[1]}
n[16] = n[14]:and_(n[6])
n[17] = n[7]:coalesce(n[15], 0)
n[18] = n[13]:sum{by = p.g}:at(p.g)
n[19] = n[5]:eq(J1)
n[20] = P:case{{p.e, n[11]}}:max{by = p.g}:at(p.g)
n[21] = P:case{{n[12], n[20]}}:max{by = p.g}:at(p.g)
n[22] = (n[17] * 3)
n[23] = n[12]:eq(n[19])
n[24] = n[2]:coalesce(n[14])
n[25] = n[22]:eq(n[17])
n[26] = P:case{{n[12], n[20]}}:max{by = p.g}:at(p.g)
n[27] = n[2]:or_(n[25])
n[28] = n[22]:gt(4)
n[29] = P:case{{n[28], n[26]}, {n[19], n[5]}}
n[30] = n[28]:or_(n[19])
n[31] = n[23]:not_()
n[32] = P:case{{n[31], n[26]}, {n[31], n[9]}}
n[33] = n[31]:eq(n[25])
n[34] = n[29]:to_month()
n[35] = n[18]:gt(3)
n[36] = n[20]:eq(J3)
n[37] = n[24]:or_(n[28])
n[38] = n[36]:choose(n[22], n[22])
n[39] = n[24]:and_(n[37])
n[40] = n[39]:and_(n[37])
n[41] = n[39]:choose(n[40], n[12])
n[42] = P:case{{n[37], n[38]}, default = n[18]}
n[43] = n[39]:and_(n[40])
n[44] = n[21]:eq(J3)
out.o1 = n[44]
out.o2 = n[42]
out.o3 = n[34]
out.o4 = n[37]
return out
