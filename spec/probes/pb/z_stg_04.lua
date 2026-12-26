
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.c:choose(q2, q)
n[2] = p.b:and_(p.c)
n[3] = p.x:sum{by = p.g}:at(p.g)
n[4] = p.e:choose(n[2], p.c)
n[5] = n[2]:choose(q2, q2)
n[6] = P:case{{p.e, n[3]}, default = p.y}
n[7] = p.e:not_()
n[8] = p.c:eq(p.b)
n[9] = n[7]:eq(n[4])
n[10] = (p.x + 2)
n[11] = n[9]:not_()
n[12] = q:to_month()
n[13] = n[12]:coalesce(n[12], D0)
n[14] = n[4]:or_(n[2])
n[15] = p.x:coalesce(n[3], 0)
n[16] = n[7]:and_(n[11])
n[17] = P:case{{n[16], n[9]}, {n[16], n[9]}, default = n[2]}
n[18] = n[17]:or_(n[17])
n[19] = (n[15] - 2)
n[20] = n[16]:choose(n[12], n[12])
n[21] = P:case{{n[9], n[11]}, {n[16], n[18]}}
n[22] = P:case{{n[16], n[20]}, {n[11], q2}}
n[23] = n[18]:not_()
n[24] = n[12]:eq(J1)
n[25] = n[6]:lag{order_by = p.id.key[1]}
n[26] = n[15]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[27] = (n[26] * 3)
n[28] = n[22]:to_month()
n[29] = (n[27] - 1)
n[30] = n[20]:to_month()
n[31] = n[21]:coalesce(n[18])
n[32] = n[27]:gt(0)
n[33] = n[21]:not_()
n[34] = n[29]:eq(n[25])
n[35] = n[25]:gt(2)
n[36] = n[35]:choose(n[12], n[20])
n[37] = n[36]:coalesce(n[36], D0)
n[38] = P:case{{n[35], p.e}, {p.e, n[35]}, default = n[35]}
n[39] = P:case{{n[34], n[30]}}:max{by = p.g}:at(p.g)
n[40] = P:case{{n[33], n[30]}, {n[38], n[22]}}
n[41] = n[26]:coalesce(n[15], 0)
n[42] = n[41]:coalesce(n[26], 0)
n[43] = n[29]:sum{by = p.g}:at(p.g)
n[44] = n[38]:choose(n[38], n[38])
out.o1 = n[44]
out.o2 = n[43]
out.o3 = n[40]
out.o4 = n[9]
return out
