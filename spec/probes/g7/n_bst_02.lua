
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q2:eq(J1)
n[2] = p.e:or_(n[1])
n[3] = q2:eq(J3)
n[4] = p.x:lag{partition_by = p.g, order_by = p.id.key[1]}
n[5] = q:coalesce(q, D0)
n[6] = p.y:sum{by = p.g}:at(p.g)
n[7] = n[3]:choose(n[3], n[3])
n[8] = q:to_month()
n[9] = p.e:not_()
n[10] = n[3]:choose(n[5], q2)
n[11] = n[9]:not_()
n[12] = n[11]:coalesce(n[11])
n[13] = P:case{{n[12], n[5]}}:max{by = p.g}:at(p.g)
n[14] = n[10]:coalesce(n[13], D0)
n[15] = P:case{{n[11], n[11]}, {n[7], n[2]}, default = n[7]}
n[16] = q2:coalesce(q2, D0)
n[17] = p.x:gt(-2)
n[18] = P:case{{n[9], n[4]}, default = p.y}
n[19] = n[11]:choose(n[1], n[15])
n[20] = P:case{{n[17], n[19]}, {n[17], n[1]}}
n[21] = p.x:sum{by = p.g}:at(p.g)
n[22] = n[4]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[23] = n[4]:coalesce(n[6], 0)
n[24] = n[14]:to_month()
n[25] = n[15]:not_()
n[26] = P:case{{n[19], n[24]}, {n[2], n[14]}}
n[27] = P:case{{n[25], n[17]}, {n[20], n[20]}, default = n[15]}
n[28] = n[23]:gt(1)
n[29] = n[17]:eq(n[28])
n[30] = n[28]:coalesce(n[28])
n[31] = n[30]:eq(n[27])
n[32] = n[31]:choose(n[31], p.e)
n[33] = p.x:eq(n[18])
n[34] = n[29]:choose(n[32], n[33])
n[35] = n[34]:eq(n[29])
n[36] = P:case{{n[1], n[16]}, {n[33], n[26]}}
n[37] = n[23]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[38] = P:case{{n[29], n[23]}, default = n[37]}
n[39] = n[35]:choose(n[32], n[9])
n[40] = (p.y - 3)
n[41] = (n[40] * 3)
n[42] = (n[40] - 3)
n[43] = n[22]:coalesce(n[42], 0)
n[44] = n[13]:to_month()
n[45] = n[36]:coalesce(n[36], D0)
n[46] = n[8]:to_month()
n[47] = p.x:eq(n[42])
n[48] = n[39]:choose(n[33], n[39])
n[49] = n[48]:and_(n[48])
n[50] = n[41]:gt(0)
n[51] = n[12]:not_()
n[52] = (n[21] * 2)
out.o1 = n[51]
out.o2 = n[52]
out.o3 = n[46]
out.o4 = n[31]
return out
