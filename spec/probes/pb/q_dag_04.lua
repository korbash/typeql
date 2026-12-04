
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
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
n[1] = (p.x - p.x)
n[2] = p.b:not_()
n[3] = p.e:and_(p.b)
n[4] = P:case{{p.b, q2}, {p.b, q}}
n[5] = p.b:eq(n[3])
n[6] = n[5]:choose(p.e, p.b)
n[7] = n[5]:and_(n[5])
n[8] = n[4]:coalesce(n[4], D0)
n[9] = n[3]:or_(n[3])
n[10] = n[5]:choose(p.y, p.y)
n[11] = P:case{{n[9], n[4]}, {n[7], n[8]}}
n[12] = n[10]:gt(1)
n[13] = n[5]:not_()
n[14] = n[10]:gt(-2)
n[15] = p.y:gt(2)
n[16] = n[15]:choose(n[8], q2)
n[17] = P:case{{n[12], n[16]}, {n[7], n[16]}}
n[18] = n[15]:choose(n[16], n[17])
n[19] = P:case{{n[6], n[10]}, default = p.x}
n[20] = P:case{{n[12], n[4]}, {n[15], n[18]}}
n[21] = n[14]:or_(n[14])
n[22] = n[18]:coalesce(n[16], D0)
n[23] = n[21]:coalesce(n[21])
n[24] = n[15]:coalesce(n[5])
n[25] = n[14]:and_(n[21])
n[26] = P:case{{n[21], n[21]}, {n[24], n[21]}, default = n[21]}
n[27] = n[15]:or_(n[25])
n[28] = n[19]:coalesce(n[19], 0)
n[29] = n[27]:coalesce(n[24])
n[30] = n[9]:choose(n[22], n[8])
n[31] = n[27]:choose(n[30], n[20])
n[32] = n[29]:or_(n[25])
n[33] = (n[19] + n[19])
n[34] = n[18]:to_month()
local o = m.view(P:filter(n[32]))
o.o1 = n[32]
o.o2 = n[33]
o.o3 = n[34]
o.o4 = n[23]
return o
