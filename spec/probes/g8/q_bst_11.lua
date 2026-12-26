
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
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
n[1] = P:case{{p.c, p.x}, default = p.y}
n[2] = P:case{{p.b, q2}}:max{by = p.g}:at(p.g)
n[3] = p.x:eq(p.y)
n[4] = n[1]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[5] = p.b:choose(q2, q)
n[6] = p.e:choose(n[3], p.b)
n[7] = (n[4] * 3)
n[8] = p.c:coalesce(n[6])
n[9] = (n[7] - n[4])
n[10] = n[2]:to_month()
n[11] = q2:eq(J1)
n[12] = n[1]:coalesce(p.x, 0)
n[13] = n[8]:not_()
n[14] = P:case{{p.e, n[11]}, {n[13], n[13]}}
n[15] = n[6]:or_(n[3])
n[16] = n[9]:gt(4)
n[17] = (n[12] * 2)
n[18] = n[15]:and_(n[16])
n[19] = n[15]:eq(n[16])
n[20] = (n[17] * 2)
n[21] = n[18]:choose(n[20], n[1])
n[22] = n[21]:gt(3)
n[23] = (n[20] + 3)
n[24] = n[18]:and_(n[19])
n[25] = n[22]:eq(n[15])
n[26] = n[10]:to_month()
n[27] = n[19]:and_(n[16])
n[28] = P:case{{n[25], n[5]}, {n[18], n[26]}}
n[29] = (n[9] - n[7])
n[30] = n[22]:coalesce(n[27])
n[31] = n[28]:eq(J3)
n[32] = (n[29] * 2)
n[33] = P:case{{n[31], q2}}:max{by = p.g}:at(p.g)
n[34] = n[23]:eq(n[23])
n[35] = n[12]:coalesce(n[32], 0)
n[36] = n[33]:to_month()
n[37] = n[35]:eq(n[23])
n[38] = P:case{{n[27], n[33]}}:max{by = p.g}:at(p.g)
n[39] = n[38]:to_month()
n[40] = n[6]:and_(n[37])
n[41] = n[39]:eq(J2)
n[42] = n[37]:eq(n[34])
n[43] = (n[35] * 2)
n[44] = n[37]:choose(n[39], n[33])
n[45] = (n[4] + n[35])
n[46] = P:case{{n[3], n[36]}, {n[42], n[39]}}
n[47] = n[19]:or_(n[37])
n[48] = (n[29] - n[21])
n[49] = P:case{{n[47], n[45]}, default = p.x}
n[50] = n[48]:eq(n[48])
n[51] = n[50]:coalesce(p.c)
n[52] = n[4]:sum{by = p.g}:at(p.g)
local o = m.view(P:filter(n[31]))
o.o1 = n[51]
o.o2 = n[52]
o.o3 = n[46]
o.o4 = n[16]
return o
