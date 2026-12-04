
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:choose(p.y, p.x)
n[2] = P:case{{p.e, q2}, {p.e, q}}
n[3] = p.b:not_()
n[4] = p.y:eq(p.x)
n[5] = p.x:gt(1)
n[6] = n[1]:eq(n[1])
n[7] = n[3]:choose(n[1], p.x)
n[8] = p.x:eq(p.x)
n[9] = n[5]:choose(p.x, n[7])
n[10] = n[4]:coalesce(n[6])
n[11] = n[10]:choose(p.e, n[5])
n[12] = n[9]:eq(n[9])
n[13] = P:case{{n[6], n[2]}}:max{by = p.g}:at(p.g)
n[14] = p.x:gt(-1)
n[15] = P:case{{n[14], n[13]}, {n[14], q2}}
n[16] = n[12]:choose(n[6], n[8])
n[17] = n[16]:eq(n[12])
n[18] = n[17]:and_(p.c)
n[19] = P:case{{n[17], n[15]}}:max{by = p.g}:at(p.g)
n[20] = n[7]:coalesce(p.x, 0)
n[21] = n[1]:sum{by = p.g}:at(p.g)
n[22] = n[19]:to_month()
n[23] = n[18]:and_(p.e)
n[24] = n[23]:choose(n[7], n[21])
n[25] = n[22]:coalesce(n[22], D0)
n[26] = (n[20] + 1)
n[27] = n[22]:coalesce(n[25], D0)
n[28] = n[15]:eq(J2)
n[29] = (n[26] * 2)
n[30] = n[16]:and_(n[14])
n[31] = n[25]:to_month()
n[32] = n[1]:coalesce(n[21], 0)
n[33] = P:case{{n[23], n[27]}}:max{by = p.g}:at(p.g)
n[34] = n[30]:eq(n[18])
n[35] = n[25]:eq(J2)
n[36] = n[26]:sum{by = p.g}:at(p.g)
local o = m.view(P:filter(n[6]))
o.o1 = n[35]
o.o2 = n[36]
o.o3 = n[33]
o.o4 = n[3]
return o
