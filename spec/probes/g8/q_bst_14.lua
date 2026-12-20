
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = (p.x + p.x)
n[2] = p.y:lag{partition_by = p.g, order_by = p.id.key[1]}
n[3] = q2:coalesce(q2, D0)
n[4] = p.e:and_(p.b)
n[5] = n[4]:or_(p.b)
n[6] = p.b:coalesce(n[5])
n[7] = n[4]:choose(q, q2)
n[8] = n[1]:sum{by = p.g}:at(p.g)
n[9] = n[6]:and_(p.e)
n[10] = n[7]:coalesce(n[7], D0)
n[11] = n[9]:coalesce(p.e)
n[12] = n[10]:coalesce(n[10], D0)
n[13] = p.e:or_(n[4])
n[14] = p.x:gt(-2)
n[15] = n[14]:not_()
n[16] = P:case{{n[14], n[9]}, {n[5], n[15]}}
n[17] = n[12]:to_month()
n[18] = P:case{{n[9], n[17]}, {n[15], n[10]}}
n[19] = n[15]:eq(n[13])
n[20] = P:case{{n[15], p.c}, {p.e, n[13]}}
n[21] = n[19]:choose(n[20], n[16])
n[22] = P:case{{n[21], n[10]}}:max{by = p.g}:at(p.g)
n[23] = n[21]:choose(n[19], n[21])
n[24] = n[8]:sum{by = p.g}:at(p.g)
n[25] = P:case{{n[23], n[17]}}:max{by = p.g}:at(p.g)
n[26] = (n[8] + n[2])
n[27] = n[20]:choose(n[24], n[26])
n[28] = n[20]:or_(n[20])
n[29] = n[26]:gt(-1)
n[30] = n[25]:coalesce(n[25], D0)
n[31] = n[30]:to_month()
n[32] = n[27]:lag{order_by = p.id.key[1]}
n[33] = n[21]:choose(n[29], n[11])
n[34] = n[31]:eq(J2)
n[35] = n[34]:choose(n[28], n[34])
n[36] = n[32]:eq(n[32])
n[37] = P:case{{n[35], n[32]}, default = n[24]}
n[38] = P:case{{n[35], n[25]}}:max{by = p.g}:at(p.g)
n[39] = n[37]:eq(n[2])
n[40] = n[26]:gt(4)
n[41] = n[27]:lag{order_by = p.id.key[1]}
n[42] = n[34]:eq(n[34])
n[43] = n[40]:choose(n[38], n[38])
n[44] = n[42]:choose(n[38], n[30])
n[45] = n[33]:or_(n[42])
n[46] = n[42]:coalesce(n[36])
n[47] = n[46]:or_(n[45])
n[48] = P:case{{n[47], q2}}:max{by = p.g}:at(p.g)
n[49] = (n[41] * 2)
n[50] = P:case{{n[46], n[12]}, {n[47], n[43]}}
n[51] = n[44]:eq(J1)
n[52] = (n[49] - n[49])
out.o1 = n[51]
out.o2 = n[52]
out.o3 = n[50]
out.o4 = n[4]
return out
