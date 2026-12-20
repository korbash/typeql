
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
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
n[1] = P:case{{p.e, q2}}:max{by = p.g}:at(p.g)
n[2] = P:case{{p.c, p.c}, {p.b, p.b}, default = p.e}
n[3] = n[2]:eq(n[2])
n[4] = p.c:not_()
n[5] = n[3]:choose(p.c, p.b)
n[6] = P:case{{p.b, q}}:max{by = p.g}:at(p.g)
n[7] = n[6]:to_month()
n[8] = n[7]:to_month()
n[9] = p.y:coalesce(p.y, 0)
n[10] = n[9]:coalesce(n[9], 0)
n[11] = n[4]:eq(n[5])
n[12] = P:case{{n[4], n[8]}, {n[11], q2}}
n[13] = p.x:gt(0)
n[14] = (n[10] + 1)
n[15] = n[13]:not_()
n[16] = (n[10] + 1)
n[17] = P:case{{n[2], n[15]}, {n[4], n[15]}, default = n[11]}
n[18] = n[9]:eq(n[16])
n[19] = n[12]:to_month()
n[20] = n[15]:choose(n[15], n[17])
n[21] = n[18]:or_(n[13])
n[22] = P:case{{n[5], n[18]}, {p.b, n[21]}, default = n[21]}
n[23] = P:case{{n[20], n[19]}, {n[21], n[19]}}
n[24] = n[2]:not_()
n[25] = n[15]:or_(n[24])
n[26] = n[16]:sum{by = p.g}:at(p.g)
n[27] = n[7]:coalesce(n[23], D0)
n[28] = n[25]:choose(n[9], n[26])
n[29] = n[25]:coalesce(n[25])
n[30] = (n[10] * 2)
n[31] = n[29]:not_()
n[32] = n[9]:lag{partition_by = p.g, order_by = p.id.key[1]}
n[33] = n[30]:eq(n[28])
n[34] = P:case{{n[31], n[24]}, {n[15], n[25]}, default = p.c}
n[35] = P:case{{n[34], n[26]}, default = n[14]}
n[36] = (p.x + n[26])
local o = m.view(P:filter(n[22]))
o.o1 = n[34]
o.o2 = n[36]
o.o3 = n[27]
o.o4 = n[2]
return o
