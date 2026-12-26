
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.x:gt(2)
n[2] = q2:eq(J2)
n[3] = p.x:sum{by = p.g}:at(p.g)
n[4] = (p.x + p.y)
n[5] = n[2]:choose(q2, q2)
n[6] = n[1]:choose(p.e, p.c)
n[7] = n[3]:eq(p.x)
n[8] = n[7]:and_(n[7])
n[9] = n[5]:to_month()
n[10] = n[6]:not_()
n[11] = n[1]:or_(n[6])
n[12] = n[11]:eq(n[8])
n[13] = n[2]:or_(n[7])
n[14] = (p.y - 2)
n[15] = n[14]:eq(n[4])
n[16] = n[3]:eq(p.x)
n[17] = (n[14] * 3)
n[18] = (n[17] + 1)
n[19] = n[17]:gt(2)
n[20] = P:case{{n[13], n[19]}, {n[11], n[13]}, default = n[15]}
n[21] = (n[18] + 3)
n[22] = n[12]:not_()
n[23] = n[21]:eq(n[21])
n[24] = n[23]:choose(q2, n[9])
n[25] = n[23]:coalesce(n[22])
n[26] = n[22]:or_(n[16])
n[27] = n[22]:coalesce(n[23])
n[28] = n[4]:gt(1)
n[29] = P:case{{n[12], n[21]}, default = p.y}
n[30] = P:case{{n[25], n[9]}}:max{by = p.g}:at(p.g)
n[31] = P:case{{n[15], n[24]}, {n[20], n[30]}}
n[32] = (n[29] - n[29])
n[33] = n[32]:lag{order_by = p.id.key[1]}
n[34] = n[33]:sum{by = p.g}:at(p.g)
n[35] = n[15]:choose(q, n[9])
n[36] = n[35]:coalesce(n[35], D0)
out.o1 = n[28]
out.o2 = n[34]
out.o3 = n[36]
out.o4 = n[16]
return out
