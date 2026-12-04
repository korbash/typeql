
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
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
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.c:choose(p.c, p.b)
n[2] = q:to_month()
n[3] = n[1]:and_(p.e)
n[4] = p.c:choose(n[2], q)
n[5] = n[2]:coalesce(q2, D0)
n[6] = n[3]:not_()
n[7] = n[6]:choose(n[4], n[5])
n[8] = p.e:choose(p.y, p.x)
n[9] = n[8]:eq(p.x)
n[10] = p.x:coalesce(p.y, 0)
n[11] = n[8]:coalesce(p.y, 0)
n[12] = n[9]:eq(n[6])
n[13] = n[9]:choose(n[5], n[5])
n[14] = n[10]:eq(p.y)
n[15] = n[3]:not_()
n[16] = n[15]:eq(n[15])
n[17] = n[10]:gt(3)
n[18] = n[17]:choose(n[14], n[9])
n[19] = n[13]:to_month()
n[20] = n[5]:to_month()
n[21] = n[18]:not_()
n[22] = n[11]:gt(1)
n[23] = P:case{{n[22], n[5]}, {n[22], n[5]}}
n[24] = n[23]:to_month()
n[25] = n[21]:eq(n[22])
n[26] = (n[11] + n[11])
n[27] = (n[26] - n[26])
n[28] = P:case{{n[25], n[14]}, {n[25], n[25]}, default = n[22]}
n[29] = P:case{{n[22], n[17]}, {n[18], n[18]}, default = n[22]}
n[30] = n[29]:or_(n[22])
n[31] = n[29]:choose(n[24], n[2])
n[32] = P:case{{n[25], n[26]}, default = p.y}
n[33] = n[1]:not_()
n[34] = n[32]:eq(n[10])
local o = m.view(P:filter(n[28]))
o.o1 = n[34]
o.o2 = n[32]
o.o3 = n[31]
o.o4 = n[34]
return o
