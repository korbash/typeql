
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q2:coalesce(q, D0)
n[2] = q:to_month()
n[3] = p.c:not_()
n[4] = p.e:or_(n[3])
n[5] = P:case{{p.e, p.y}, default = p.y}
n[6] = n[3]:choose(n[2], n[2])
n[7] = P:case{{p.b, q}, {n[4], n[6]}}
n[8] = n[3]:or_(n[4])
n[9] = n[8]:or_(n[8])
n[10] = n[8]:choose(n[6], n[1])
n[11] = (p.x * 3)
n[12] = n[9]:choose(q2, n[10])
n[13] = (n[11] - 3)
n[14] = n[13]:eq(p.y)
n[15] = p.x:gt(0)
n[16] = n[10]:coalesce(n[7], D0)
n[17] = n[16]:to_month()
n[18] = (p.y - 3)
n[19] = n[18]:eq(p.y)
n[20] = n[19]:choose(n[16], n[6])
n[21] = p.c:choose(n[20], n[20])
n[22] = n[8]:choose(n[21], n[21])
n[23] = n[21]:to_month()
n[24] = (n[18] - p.x)
n[25] = n[15]:choose(n[24], n[18])
n[26] = n[3]:choose(n[22], n[12])
n[27] = n[22]:to_month()
n[28] = (n[25] * 2)
n[29] = n[27]:eq(J1)
n[30] = n[27]:eq(J2)
n[31] = n[23]:eq(J3)
n[32] = P:case{{p.c, n[28]}, default = n[13]}
n[33] = n[30]:and_(n[14])
n[34] = (p.y - 3)
n[35] = n[33]:and_(p.c)
n[36] = n[26]:coalesce(n[20], D0)
n[37] = (n[34] * 2)
n[38] = n[31]:choose(n[25], n[5])
n[39] = n[27]:to_month()
n[40] = n[30]:not_()
n[41] = n[32]:eq(n[13])
n[42] = n[22]:eq(J3)
n[43] = (n[34] - n[38])
n[44] = p.y:coalesce(n[34], 0)
n[45] = n[42]:coalesce(n[42])
n[46] = p.e:choose(n[22], n[26])
n[47] = n[30]:eq(n[35])
n[48] = n[26]:coalesce(n[46], D0)
local o = m.view(P:filter(n[8]))
o.o1 = n[47]
o.o2 = n[44]
o.o3 = n[48]
o.o4 = n[33]
return o
