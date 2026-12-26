
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.y:eq(p.x)
n[2] = p.c:coalesce(n[1])
n[3] = n[2]:choose(p.x, p.x)
n[4] = n[2]:not_()
n[5] = n[3]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[6] = n[5]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[7] = P:case{{n[2], n[4]}, {p.e, n[4]}}
n[8] = n[1]:choose(n[6], n[5])
n[9] = n[4]:choose(q2, q2)
n[10] = n[4]:choose(n[4], n[4])
n[11] = P:case{{n[2], p.x}, default = p.x}
n[12] = n[2]:eq(n[1])
n[13] = n[4]:choose(n[3], n[11])
n[14] = n[12]:or_(n[1])
n[15] = P:case{{n[10], q}, {n[14], q2}}
n[16] = n[4]:or_(p.e)
n[17] = n[16]:coalesce(n[10])
n[18] = n[3]:gt(3)
n[19] = n[15]:coalesce(q2, D0)
n[20] = n[11]:eq(n[13])
n[21] = n[1]:coalesce(n[12])
n[22] = n[4]:not_()
n[23] = n[19]:coalesce(n[19], D0)
n[24] = n[1]:choose(n[19], q)
n[25] = (n[13] - 2)
n[26] = n[4]:eq(n[21])
n[27] = n[26]:choose(n[26], n[26])
n[28] = n[23]:eq(J2)
n[29] = (n[25] * 2)
n[30] = n[28]:not_()
n[31] = P:case{{n[21], n[30]}, {n[30], n[20]}, default = n[16]}
n[32] = p.y:sum{by = p.g}:at(p.g)
n[33] = P:case{{n[22], n[19]}}:max{by = p.g}:at(p.g)
n[34] = n[24]:coalesce(n[23], D0)
n[35] = P:case{{n[31], n[33]}}:max{by = p.g}:at(p.g)
n[36] = n[26]:eq(n[10])
n[37] = n[36]:not_()
n[38] = n[37]:choose(n[37], n[37])
n[39] = n[24]:coalesce(n[15], D0)
n[40] = n[29]:lag{order_by = p.id.key[1]}
n[41] = P:case{{n[36], n[35]}}:max{by = p.g}:at(p.g)
n[42] = n[37]:or_(n[2])
n[43] = n[42]:choose(n[38], n[38])
n[44] = n[3]:sum{by = p.g}:at(p.g)
local o = m.view(P:filter(n[38]))
o.o1 = n[43]
o.o2 = n[44]
o.o3 = n[41]
o.o4 = n[20]
return o
