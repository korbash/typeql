
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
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
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.y:gt(-2)
n[2] = p.x:coalesce(p.y, 0)
n[3] = p.e:eq(n[1])
n[4] = n[3]:choose(q2, q2)
n[5] = p.y:eq(p.x)
n[6] = (p.y + 2)
n[7] = p.e:and_(p.e)
n[8] = P:case{{n[1], q2}, {n[3], q}}
n[9] = n[7]:choose(n[7], n[7])
n[10] = P:case{{n[9], n[9]}, {p.c, n[9]}}
n[11] = (p.x * 3)
n[12] = q:eq(J3)
n[13] = n[11]:eq(p.y)
n[14] = P:case{{n[13], n[8]}, {n[13], q2}}
n[15] = n[7]:eq(n[13])
n[16] = n[9]:eq(n[13])
n[17] = q2:eq(J1)
n[18] = n[14]:eq(J1)
n[19] = (n[2] + 3)
n[20] = n[18]:eq(n[13])
n[21] = p.x:coalesce(n[2], 0)
n[22] = q:coalesce(q, D0)
n[23] = n[20]:coalesce(n[17])
n[24] = P:case{{n[7], n[22]}, {n[20], n[14]}}
n[25] = P:case{{n[23], n[24]}, {n[18], q}}
n[26] = p.y:gt(1)
n[27] = n[26]:not_()
n[28] = n[12]:not_()
n[29] = n[28]:or_(n[28])
n[30] = n[22]:eq(J1)
n[31] = n[30]:choose(n[19], n[19])
n[32] = q:coalesce(n[4], D0)
n[33] = p.b:and_(n[15])
n[34] = (n[31] + 1)
n[35] = n[31]:coalesce(n[34], 0)
n[36] = P:case{{n[33], n[15]}, {n[33], n[30]}}
local o = m.view(P:filter(n[16]))
o.o1 = n[36]
o.o2 = n[35]
o.o3 = n[32]
o.o4 = n[5]
return o
