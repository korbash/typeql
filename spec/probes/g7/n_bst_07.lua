
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q:eq(J1)
n[2] = (p.x * 3)
n[3] = P:case{{p.b, q2}, {n[1], q}}
n[4] = P:case{{n[1], q}, {p.b, q2}}
n[5] = n[3]:coalesce(n[4], D0)
n[6] = q:coalesce(n[3], D0)
n[7] = q:eq(J3)
n[8] = p.b:not_()
n[9] = n[1]:choose(n[7], p.e)
n[10] = p.c:eq(n[8])
n[11] = n[3]:eq(J3)
n[12] = n[3]:eq(J3)
n[13] = n[10]:not_()
n[14] = p.x:coalesce(n[2], 0)
n[15] = n[13]:coalesce(n[9])
n[16] = n[15]:choose(n[9], n[13])
n[17] = P:case{{n[13], n[6]}, {n[10], n[5]}}
n[18] = n[16]:or_(n[16])
n[19] = n[4]:eq(J1)
n[20] = p.y:sum{by = p.g}:at(p.g)
n[21] = P:case{{n[19], n[3]}}:max{by = p.g}:at(p.g)
n[22] = n[15]:choose(n[20], n[2])
n[23] = n[19]:or_(n[19])
n[24] = n[6]:eq(J3)
n[25] = n[24]:choose(n[3], n[21])
n[26] = n[17]:to_month()
n[27] = P:case{{n[24], n[2]}, default = p.y}
n[28] = n[9]:and_(n[23])
n[29] = n[27]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[30] = (n[20] - 3)
n[31] = (p.x * 2)
n[32] = n[6]:coalesce(n[26], D0)
n[33] = n[32]:eq(J3)
n[34] = n[20]:lag{order_by = p.id.key[1]}
n[35] = n[32]:coalesce(n[21], D0)
n[36] = n[28]:or_(n[28])
n[37] = (n[34] + n[34])
n[38] = (n[27] + p.y)
n[39] = n[36]:choose(n[38], n[29])
n[40] = n[29]:gt(-2)
n[41] = n[36]:choose(n[35], n[32])
n[42] = n[39]:gt(1)
n[43] = P:case{{n[40], n[25]}}:max{by = p.g}:at(p.g)
n[44] = (n[39] * 2)
out.o1 = n[42]
out.o2 = n[44]
out.o3 = n[43]
out.o4 = n[7]
return out
