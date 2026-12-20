
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:or_(p.c)
n[2] = p.y:gt(0)
n[3] = p.y:eq(p.y)
n[4] = n[3]:not_()
n[5] = P:case{{n[4], q}}:max{by = p.g}:at(p.g)
n[6] = P:case{{n[3], q}}:max{by = p.g}:at(p.g)
n[7] = n[6]:eq(J3)
n[8] = n[2]:choose(p.y, p.y)
n[9] = P:case{{n[4], p.x}, default = p.y}
n[10] = q2:to_month()
n[11] = p.c:choose(q, n[10])
n[12] = (n[9] - 2)
n[13] = n[3]:not_()
n[14] = n[13]:not_()
n[15] = p.y:eq(p.y)
n[16] = n[14]:not_()
n[17] = n[8]:coalesce(n[8], 0)
n[18] = n[7]:eq(n[15])
n[19] = n[17]:gt(-1)
n[20] = n[12]:eq(n[17])
n[21] = n[17]:gt(0)
n[22] = n[21]:choose(q2, q)
n[23] = q2:eq(J3)
n[24] = n[22]:to_month()
n[25] = n[21]:choose(n[8], p.y)
n[26] = (n[9] * 2)
n[27] = n[16]:or_(n[14])
n[28] = n[4]:choose(n[17], n[12])
n[29] = n[24]:eq(J1)
n[30] = (n[25] - 1)
n[31] = n[19]:choose(n[29], n[29])
n[32] = n[10]:coalesce(n[22], D0)
n[33] = n[31]:choose(n[32], n[32])
n[34] = n[21]:and_(n[21])
n[35] = (n[28] * 2)
n[36] = n[9]:sum{by = p.g}:at(p.g)
n[37] = n[2]:choose(n[25], n[36])
n[38] = p.x:eq(n[28])
n[39] = P:case{{n[38], n[22]}}:max{by = p.g}:at(p.g)
n[40] = n[19]:choose(n[37], p.x)
n[41] = n[4]:choose(n[17], n[36])
n[42] = n[24]:to_month()
n[43] = p.y:lag{order_by = p.id.key[1]}
n[44] = n[41]:sum{by = p.g}:at(p.g)
out.o1 = n[38]
out.o2 = n[44]
out.o3 = n[42]
out.o4 = n[2]
return out
