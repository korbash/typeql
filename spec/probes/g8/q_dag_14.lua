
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
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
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
n[1] = q2:coalesce(q2, D0)
n[2] = p.c:or_(p.e)
n[3] = p.b:coalesce(n[2])
n[4] = p.c:choose(p.x, p.x)
n[5] = q:coalesce(q2, D0)
n[6] = P:case{{p.b, q2}, {p.e, n[5]}}
n[7] = p.y:gt(2)
n[8] = n[3]:coalesce(n[3])
n[9] = p.c:choose(n[8], p.e)
n[10] = n[7]:coalesce(p.b)
n[11] = p.x:coalesce(p.y, 0)
n[12] = n[6]:eq(J1)
n[13] = n[12]:choose(n[6], q2)
n[14] = n[13]:to_month()
n[15] = P:case{{n[8], n[11]}, default = n[11]}
n[16] = P:case{{p.c, n[12]}, {p.c, n[7]}}
n[17] = p.b:and_(n[16])
n[18] = p.y:gt(4)
n[19] = P:case{{n[18], n[4]}, default = n[15]}
n[20] = P:case{{n[17], n[15]}, default = n[4]}
n[21] = p.b:choose(p.b, p.b)
n[22] = P:case{{n[12], n[13]}, {p.e, n[1]}}
n[23] = p.e:not_()
n[24] = (n[19] * 3)
n[25] = P:case{{p.e, n[1]}, {n[16], n[14]}}
n[26] = n[23]:or_(n[23])
n[27] = P:case{{n[21], n[6]}, {n[26], n[25]}}
n[28] = n[24]:coalesce(n[11], 0)
n[29] = P:case{{n[21], n[6]}, {n[16], n[25]}}
n[30] = n[21]:choose(n[27], n[6])
n[31] = n[11]:gt(-2)
n[32] = (n[28] * 2)
n[33] = P:case{{n[7], n[24]}, default = n[28]}
n[34] = n[21]:choose(n[26], n[31])
local o = m.view(P:filter(n[7]))
o.o1 = n[34]
o.o2 = n[33]
o.o3 = n[30]
o.o4 = n[17]
return o
