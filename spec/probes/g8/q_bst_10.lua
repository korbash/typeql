
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.b:and_(p.b)
n[2] = n[1]:or_(n[1])
n[3] = p.c:eq(n[2])
n[4] = n[3]:eq(n[1])
n[5] = P:case{{n[3], q}}:max{by = p.g}:at(p.g)
n[6] = n[5]:to_month()
n[7] = n[4]:choose(n[3], n[4])
n[8] = q2:coalesce(n[6], D0)
n[9] = n[5]:to_month()
n[10] = p.c:choose(n[3], n[1])
n[11] = (p.x + 1)
n[12] = n[10]:not_()
n[13] = n[3]:choose(n[6], q2)
n[14] = n[12]:choose(n[10], n[12])
n[15] = n[6]:to_month()
n[16] = n[14]:or_(n[12])
n[17] = (p.x + 3)
n[18] = n[17]:sum{by = p.g}:at(p.g)
n[19] = (n[11] - n[18])
n[20] = n[15]:coalesce(n[5], D0)
n[21] = p.c:not_()
n[22] = P:case{{n[21], n[20]}}:max{by = p.g}:at(p.g)
n[23] = n[10]:choose(n[9], n[13])
n[24] = p.x:coalesce(p.y, 0)
n[25] = P:case{{n[21], n[23]}, {n[7], n[13]}}
n[26] = (n[24] - 3)
n[27] = n[21]:and_(n[12])
n[28] = P:case{{n[21], n[15]}, {n[27], n[23]}}
n[29] = P:case{{n[27], n[23]}, {n[27], n[28]}}
n[30] = n[29]:coalesce(n[29], D0)
n[31] = n[29]:to_month()
n[32] = n[18]:eq(n[19])
n[33] = n[12]:coalesce(n[21])
n[34] = n[24]:sum{by = p.g}:at(p.g)
n[35] = n[34]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[36] = n[35]:sum{by = p.g}:at(p.g)
n[37] = n[34]:gt(0)
n[38] = n[32]:not_()
n[39] = n[32]:or_(n[21])
n[40] = (n[19] + 1)
n[41] = n[37]:choose(n[29], n[31])
n[42] = n[36]:gt(2)
n[43] = n[41]:eq(J2)
n[44] = (n[40] * 3)
out.o1 = n[43]
out.o2 = n[44]
out.o3 = n[41]
out.o4 = n[7]
return out
