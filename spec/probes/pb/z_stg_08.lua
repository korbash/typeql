
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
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
n[1] = q2:coalesce(q, D0)
n[2] = p.b:choose(q, n[1])
n[3] = p.y:coalesce(p.y, 0)
n[4] = p.x:eq(n[3])
n[5] = p.c:coalesce(n[4])
n[6] = p.b:coalesce(n[5])
n[7] = n[3]:sum{by = p.g}:at(p.g)
n[8] = n[6]:choose(n[1], q)
n[9] = p.x:coalesce(p.x, 0)
n[10] = p.b:choose(n[4], n[4])
n[11] = p.y:sum{by = p.g}:at(p.g)
n[12] = n[8]:to_month()
n[13] = P:case{{n[4], n[12]}}:max{by = p.g}:at(p.g)
n[14] = n[10]:choose(p.c, p.b)
n[15] = p.e:choose(q2, q2)
n[16] = n[15]:to_month()
n[17] = p.b:coalesce(n[6])
n[18] = n[8]:coalesce(n[2], D0)
n[19] = n[6]:choose(n[9], n[3])
n[20] = n[19]:eq(p.y)
n[21] = p.b:not_()
n[22] = (p.y * 3)
n[23] = P:case{{n[4], n[18]}, {n[4], q}}
n[24] = n[21]:coalesce(n[21])
n[25] = n[13]:coalesce(n[13], D0)
n[26] = n[3]:eq(n[22])
n[27] = n[17]:not_()
n[28] = n[24]:coalesce(n[27])
n[29] = n[24]:not_()
n[30] = n[28]:choose(n[29], p.e)
n[31] = P:case{{n[30], n[29]}, {n[6], n[4]}}
n[32] = n[25]:coalesce(n[25], D0)
n[33] = n[3]:gt(1)
n[34] = n[14]:or_(n[31])
n[35] = P:case{{n[30], n[9]}, default = n[11]}
n[36] = p.c:coalesce(n[14])
n[37] = n[28]:or_(n[36])
n[38] = n[37]:choose(n[32], n[18])
n[39] = n[32]:eq(J2)
n[40] = n[31]:not_()
n[41] = P:case{{n[37], q2}, {n[40], n[38]}}
n[42] = n[25]:to_month()
n[43] = n[35]:sum{by = p.g}:at(p.g)
n[44] = n[3]:eq(n[43])
n[45] = n[39]:eq(p.c)
n[46] = n[44]:choose(n[44], n[45])
n[47] = n[41]:to_month()
n[48] = n[41]:to_month()
n[49] = n[39]:and_(n[34])
n[50] = n[43]:sum{by = p.g}:at(p.g)
n[51] = n[48]:eq(J3)
n[52] = n[51]:choose(n[50], n[35])
local o = m.view(P:filter(n[33]))
o.o1 = n[51]
o.o2 = n[52]
o.o3 = n[48]
o.o4 = n[17]
return o
